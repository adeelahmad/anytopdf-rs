//! The live progress line `convert` draws on a terminal: files done, the file
//! being read, the enrichment pass and an estimate of the time left.

use anytopdf_core::{PipelineEvent, Stage};
use std::{
    io::{IsTerminal, Write},
    time::{Duration, Instant},
};

const BAR: usize = 20;
const REDRAW: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, PartialEq)]
enum Phase {
    Idle,
    Import,
    Enrich { enricher: String },
    Render { pages: usize },
}

pub(super) struct Progress {
    out: Option<Box<dyn Write>>,
    width: usize,
    phase: Phase,
    sources_total: usize,
    sources_done: usize,
    units_total: usize,
    /// Position in the unit list of the current enrichment pass.
    unit_position: usize,
    current: String,
    phase_started: Instant,
    last_draw: Option<Instant>,
    drawn: usize,
}

impl Progress {
    /// Draws on stderr only when it is a terminal and nothing else (quiet or
    /// NDJSON events) owns it. `ANYTOPDF_PROGRESS=0` turns it off.
    pub(super) fn stderr(sources: usize, enabled: bool) -> Self {
        let wanted = enabled
            && std::env::var("ANYTOPDF_PROGRESS").map_or(true, |v| v != "0")
            && std::io::stderr().is_terminal();
        let out: Option<Box<dyn Write>> = wanted.then(|| Box::new(std::io::stderr()) as _);
        let width = std::env::var("COLUMNS")
            .ok()
            .and_then(|c| c.parse().ok())
            .filter(|w: &usize| *w >= 40)
            .unwrap_or(80);
        Self::new(out, width, sources)
    }

    fn new(out: Option<Box<dyn Write>>, width: usize, sources: usize) -> Self {
        Self {
            out,
            width,
            phase: Phase::Idle,
            sources_total: sources,
            sources_done: 0,
            units_total: 0,
            unit_position: 0,
            current: String::new(),
            phase_started: Instant::now(),
            last_draw: None,
            drawn: 0,
        }
    }

    pub(super) fn on_event(&mut self, event: &PipelineEvent) {
        if self.out.is_none() {
            return;
        }
        self.apply(event, Instant::now());
    }

    fn apply(&mut self, event: &PipelineEvent, now: Instant) {
        let mut force = false;
        match event {
            PipelineEvent::StageStarted(Stage::Import) => {
                self.enter(Phase::Import, now);
                force = true;
            }
            PipelineEvent::SourceStarted { path, .. } => {
                self.current = path.file_name().map_or_else(
                    || path.display().to_string(),
                    |n| n.to_string_lossy().into(),
                );
            }
            PipelineEvent::SourceImported { units, .. } => {
                self.sources_done += 1;
                self.units_total += units;
            }
            PipelineEvent::SourceSkipped { .. } => self.sources_done += 1,
            PipelineEvent::UnitStarted { unit, enricher, .. } => {
                if !matches!(&self.phase, Phase::Enrich { enricher: e } if e == enricher) {
                    self.enter(
                        Phase::Enrich {
                            enricher: enricher.clone(),
                        },
                        now,
                    );
                    force = true;
                }
                self.unit_position = *unit;
            }
            PipelineEvent::UnitFinished { unit, .. } => self.unit_position = unit + 1,
            PipelineEvent::StageFinished(Stage::Enrich) => {
                self.unit_position = self.units_total;
            }
            _ => return,
        }
        self.draw(now, force);
    }

    /// Shown while the PDF is laid out and written; it has no steps to count.
    pub(super) fn rendering(&mut self, pages: usize) {
        if self.out.is_some() {
            let now = Instant::now();
            self.enter(Phase::Render { pages }, now);
            self.draw(now, true);
        }
    }

    /// Wipes the line so ordinary messages print on a clean row.
    pub(super) fn clear(&mut self) {
        if self.drawn == 0 {
            return;
        }
        let blank = " ".repeat(self.drawn);
        if let Some(out) = self.out.as_mut() {
            let _ = write!(out, "\r{blank}\r");
            let _ = out.flush();
        }
        self.drawn = 0;
        self.last_draw = None;
    }

    fn enter(&mut self, phase: Phase, now: Instant) {
        self.phase = phase;
        self.phase_started = now;
        self.unit_position = 0;
    }

    fn draw(&mut self, now: Instant, force: bool) {
        if !force
            && self
                .last_draw
                .is_some_and(|t| now.duration_since(t) < REDRAW)
        {
            return;
        }
        let line = self.line(now);
        let pad = self.drawn.saturating_sub(line.chars().count());
        if let Some(out) = self.out.as_mut() {
            let _ = write!(out, "\r{line}{}", " ".repeat(pad));
            let _ = out.flush();
        }
        self.drawn = line.chars().count();
        self.last_draw = Some(now);
    }

    fn line(&self, now: Instant) -> String {
        let elapsed = now.duration_since(self.phase_started);
        let (label, done, total, detail) = match &self.phase {
            Phase::Idle => return String::new(),
            Phase::Import => (
                "Reading".to_string(),
                self.sources_done,
                self.sources_total,
                format!("{}/{} files", self.sources_done, self.sources_total),
            ),
            Phase::Enrich { enricher } => (
                format!("Analyzing ({enricher})"),
                self.unit_position,
                self.units_total.max(self.unit_position),
                format!(
                    "{}/{} pages",
                    self.unit_position,
                    self.units_total.max(self.unit_position)
                ),
            ),
            Phase::Render { pages } => {
                return truncate(
                    &format!("Writing PDF from {pages} pages · {}", clock(elapsed)),
                    self.width - 1,
                );
            }
        };
        let filled = (done * BAR).checked_div(total).unwrap_or(0).min(BAR);
        let bar = format!(
            "[{}{}{}]",
            "=".repeat(filled),
            if filled < BAR { ">" } else { "" },
            " ".repeat(BAR - filled - usize::from(filled < BAR))
        );
        let eta = remaining(elapsed, done, total)
            .map_or_else(String::new, |left| format!(" · {} left", clock(left)));
        let mut line = format!("{label} {bar} {detail}{eta}");
        if matches!(self.phase, Phase::Import) && !self.current.is_empty() {
            line.push_str(" · ");
            line.push_str(&self.current);
        }
        truncate(&line, self.width - 1)
    }
}

impl Drop for Progress {
    fn drop(&mut self) {
        self.clear();
    }
}

/// Time left at the pace so far; `None` until there is a pace to go by.
fn remaining(elapsed: Duration, done: usize, total: usize) -> Option<Duration> {
    if done == 0 || done >= total || elapsed < Duration::from_secs(2) {
        return None;
    }
    Some(elapsed.mul_f64((total - done) as f64 / done as f64))
}

fn clock(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m{:02}s", s / 60, s % 60),
        _ => format!("{}h{:02}m", s / 3600, (s % 3600) / 60),
    }
}

fn truncate(line: &str, width: usize) -> String {
    if line.chars().count() <= width {
        return line.to_string();
    }
    let mut out: String = line.chars().take(width.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        path::PathBuf,
        sync::{Arc, Mutex},
    };

    #[derive(Clone, Default)]
    struct Shared(Arc<Mutex<Vec<u8>>>);
    impl Write for Shared {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    fn started(i: usize, name: &str) -> PipelineEvent {
        PipelineEvent::SourceStarted {
            index: i,
            path: PathBuf::from(format!("/photos/{name}")),
        }
    }

    fn imported(i: usize, units: usize) -> PipelineEvent {
        PipelineEvent::SourceImported {
            index: i,
            path: PathBuf::new(),
            units,
        }
    }

    #[test]
    fn import_line_shows_files_done_current_file_and_time_left() {
        let t0 = Instant::now();
        let mut p = Progress::new(Some(Box::new(Shared::default())), 120, 4);
        p.apply(&PipelineEvent::StageStarted(Stage::Import), t0);
        p.apply(&started(0, "a.jpg"), t0);
        p.apply(&imported(0, 1), t0 + Duration::from_secs(5));
        p.apply(&started(1, "IMG_0042.jpg"), t0 + Duration::from_secs(5));
        assert_eq!(
            p.line(t0 + Duration::from_secs(10)),
            "Reading [=====>              ] 1/4 files · 30s left · IMG_0042.jpg"
        );
    }

    #[test]
    fn enrich_passes_count_pages_and_restart_per_enricher() {
        let t0 = Instant::now();
        let mut p = Progress::new(Some(Box::new(Shared::default())), 120, 2);
        p.apply(&imported(0, 3), t0);
        p.apply(&imported(1, 1), t0);
        let unit = |unit, enricher: &str, finished| {
            let enricher = enricher.to_string();
            if finished {
                PipelineEvent::UnitFinished {
                    unit,
                    source: 0,
                    enricher,
                }
            } else {
                PipelineEvent::UnitStarted {
                    unit,
                    source: 0,
                    enricher,
                }
            }
        };
        p.apply(&unit(0, "ocr", false), t0);
        p.apply(&unit(0, "ocr", true), t0);
        p.apply(&unit(1, "ocr", false), t0);
        p.apply(&unit(1, "ocr", true), t0);
        assert_eq!(
            p.line(t0 + Duration::from_secs(4)),
            "Analyzing (ocr) [==========>         ] 2/4 pages · 4s left"
        );
        p.apply(&unit(0, "objects", false), t0 + Duration::from_secs(4));
        assert_eq!(
            p.line(t0 + Duration::from_secs(5)),
            "Analyzing (objects) [>                   ] 0/4 pages"
        );
    }

    #[test]
    fn lines_fit_the_terminal_and_clear_wipes_them() {
        let sink = Shared::default();
        let t0 = Instant::now();
        let mut p = Progress::new(Some(Box::new(sink.clone())), 40, 1);
        p.apply(&PipelineEvent::StageStarted(Stage::Import), t0);
        p.apply(&started(0, &"x".repeat(80)), t0 + Duration::from_secs(1));
        assert_eq!(p.line(t0).chars().count(), 39);
        p.clear();
        let written = String::from_utf8(sink.0.lock().unwrap().clone()).unwrap();
        assert!(
            written.ends_with(&format!("\r{}\r", " ".repeat(39))),
            "{written:?}"
        );
        assert_eq!(p.drawn, 0);
    }

    #[test]
    fn a_hidden_bar_writes_nothing() {
        let mut p = Progress::new(None, 80, 1);
        p.on_event(&PipelineEvent::StageStarted(Stage::Import));
        p.rendering(3);
        p.clear();
        assert_eq!(p.drawn, 0);
    }

    #[test]
    fn clock_and_eta_formats() {
        assert_eq!(clock(Duration::from_secs(9)), "9s");
        assert_eq!(clock(Duration::from_secs(125)), "2m05s");
        assert_eq!(clock(Duration::from_secs(7322)), "2h02m");
        assert_eq!(remaining(Duration::from_secs(1), 1, 4), None);
        assert_eq!(
            remaining(Duration::from_secs(10), 1, 4),
            Some(Duration::from_secs(30))
        );
        assert_eq!(remaining(Duration::from_secs(10), 4, 4), None);
    }
}
