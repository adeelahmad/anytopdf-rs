//! Maps pipeline events to NDJSON events and the progress line, and stops the
//! run when a disk is nearly full.

use super::{Sink, emit, progress, shown};
use crate::events::Event;
use anytopdf_core::{PipelineEvent, PipelineObserver, Profile, Stage};

pub(super) struct EventObserver<'a> {
    pub(super) sink: &'a mut Sink,
    pub(super) profile: Profile,
    pub(super) progress: &'a mut progress::Progress,
    pub(super) space: Option<crate::diskspace::SpaceWatch>,
}

impl PipelineObserver for EventObserver<'_> {
    fn should_stop(&mut self) -> Option<String> {
        self.space.as_mut()?.check()
    }

    fn on_event(&mut self, event: &PipelineEvent) {
        self.progress.on_event(event);
        let profile = self.profile;
        let mapped = match event {
            PipelineEvent::StageStarted(stage) => Event::StageStarted {
                stage: Stage::as_str(*stage),
            },
            PipelineEvent::StageFinished(stage) => Event::StageFinished {
                stage: Stage::as_str(*stage),
            },
            PipelineEvent::SourceStarted { index, path } => Event::SourceStarted {
                index: *index,
                input: shown(profile, path),
            },
            PipelineEvent::SourceImported { index, path, units } => Event::SourceImported {
                index: *index,
                input: shown(profile, path),
                units: *units,
            },
            PipelineEvent::SourceSkipped { index, path, code } => Event::SourceSkipped {
                index: *index,
                input: shown(profile, path),
                code: code.as_str().to_string(),
            },
            PipelineEvent::UnitStarted {
                unit,
                source,
                enricher,
            } => Event::UnitStarted {
                unit: *unit,
                source: *source,
                enricher: enricher.clone(),
            },
            PipelineEvent::UnitFinished {
                unit,
                source,
                enricher,
            } => Event::UnitFinished {
                unit: *unit,
                source: *source,
                enricher: enricher.clone(),
            },
        };
        emit(self.sink, mapped);
    }
}
