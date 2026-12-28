use crate::DiagnosticCode;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Discover,
    Import,
    Enrich,
    Render,
}

impl Stage {
    pub const ALL: [Stage; 4] = [Stage::Discover, Stage::Import, Stage::Enrich, Stage::Render];

    pub fn as_str(self) -> &'static str {
        match self {
            Stage::Discover => "discover",
            Stage::Import => "import",
            Stage::Enrich => "enrich",
            Stage::Render => "render",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PipelineEvent {
    StageStarted(Stage),
    StageFinished(Stage),
    SourceStarted {
        index: usize,
        path: PathBuf,
    },
    SourceImported {
        index: usize,
        path: PathBuf,
        units: usize,
    },
    SourceSkipped {
        index: usize,
        path: PathBuf,
        code: DiagnosticCode,
    },
    UnitStarted {
        unit: usize,
        source: usize,
        enricher: String,
    },
    UnitFinished {
        unit: usize,
        source: usize,
        enricher: String,
    },
}

pub trait PipelineObserver {
    fn on_event(&mut self, event: &PipelineEvent);

    /// Asked before each input and each unit enrichment; a reason stops the
    /// run there with [`PipelineStopped`] (work already checkpointed is kept).
    fn should_stop(&mut self) -> Option<String> {
        None
    }
}

/// The observer asked the pipeline to stop, for example because the disk is
/// nearly full.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct PipelineStopped(pub String);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_names_are_stable_and_ordered() {
        assert_eq!(
            Stage::ALL.map(Stage::as_str),
            ["discover", "import", "enrich", "render"]
        );
    }
}
