use super::{Sink, report_diagnostic};
use crate::exit::{CliError, ExitClass, Redactor, fail, tag};
use anyhow::{Context, Result};
use anytopdf_core::{
    ChunkSet, Diagnostic, DiagnosticCode, DocumentGraph, Manifest, Pipeline, PipelineRun, Profile,
};
use anytopdf_pdf::{CHUNKS_FILE, EmbeddedFile, MANIFEST_FILE, embed_files, read_embedded_files};
use std::path::Path;

pub(super) struct StagedDocument {
    /// The finished PDF, kept on disk until it is published.
    pub(super) path: std::path::PathBuf,
    pub(super) pages: usize,
    pub(super) sources: Vec<serde_json::Value>,
    pub(super) sidecars: Option<(Vec<u8>, Vec<u8>)>,
    pub(super) index: Option<anytopdf_index::Document>,
}

/// Render like [`stage_document`]; when the renderer fails on a document of several
/// sources, render each source alone to find the ones it cannot draw, leave those out
/// with a `render.failed` skip and render the rest, so one bad file never costs the
/// whole PDF. Returns the document and the skips.
pub(super) fn stage_isolating(
    pipeline: &Pipeline,
    run: &mut PipelineRun,
    options: (&str, bool, bool),
    staged: &Path,
    redactor: &Redactor,
    sink: &mut Sink,
    profile: Profile,
) -> Result<(StagedDocument, Vec<Diagnostic>), CliError> {
    let error = match stage_document(pipeline, run, options, staged, redactor, sink, profile) {
        Ok(doc) => return Ok((doc, Vec::new())),
        Err(e) if e.class == ExitClass::Render && run.graph.sources.len() > 1 => e,
        Err(e) => return Err(e),
    };
    let whole = std::mem::take(&mut run.graph);
    let probe = staged.with_extension("probe.pdf");
    let mut skipped = Vec::new();
    let mut bad = Vec::new();
    for source in &whole.sources {
        run.graph = DocumentGraph {
            sources: vec![source.clone()],
            units: whole
                .units
                .iter()
                .filter(|u| u.source_id == source.id)
                .cloned()
                .collect(),
            metadata: whole.metadata.clone(),
        };
        if run.graph.units.is_empty() {
            continue;
        }
        if let Err(e) = pipeline.render(run, options.0, &probe) {
            bad.push(source.id);
            skipped.push(Diagnostic::for_input(
                DiagnosticCode::RenderFailed,
                &source.path,
                format!(
                    "rendering {} failed, left out: {e:#}",
                    source.path.display()
                ),
            ));
        }
    }
    let _ = std::fs::remove_file(&probe);
    run.graph = DocumentGraph {
        sources: whole
            .sources
            .iter()
            .filter(|s| !bad.contains(&s.id))
            .cloned()
            .collect(),
        units: whole
            .units
            .iter()
            .filter(|u| !bad.contains(&u.source_id))
            .cloned()
            .collect(),
        metadata: whole.metadata,
    };
    if bad.is_empty() || run.graph.units.is_empty() {
        return Err(error);
    }
    for d in &skipped {
        report_diagnostic(sink, d, redactor, profile);
    }
    let doc = stage_document(pipeline, run, options, staged, redactor, sink, profile)?;
    Ok((doc, skipped))
}

pub(super) fn stage_document(
    pipeline: &Pipeline,
    run: &PipelineRun,
    (renderer, strict, index): (&str, bool, bool),
    staged: &Path,
    redactor: &Redactor,
    sink: &mut Sink,
    profile: Profile,
) -> Result<StagedDocument, CliError> {
    let report = tag(ExitClass::Render, pipeline.render(run, renderer, staged))?;
    for warning in &report.warnings {
        report_diagnostic(
            sink,
            &Diagnostic::new(DiagnosticCode::RenderWarning, warning),
            redactor,
            profile,
        );
    }
    if strict && !report.warnings.is_empty() {
        return Err(fail(
            ExitClass::Strict,
            "strict conversion stopped on rendering warnings",
        ));
    }
    let bytes = tag(
        ExitClass::Render,
        std::fs::read(staged).context("renderer did not produce output"),
    )?;
    if !bytes.starts_with(b"%PDF-") || report.pages == 0 {
        return Err(fail(
            ExitClass::Render,
            "renderer did not produce a valid PDF",
        ));
    }
    let built = Manifest::build(&run.graph, &report);
    let sources: Vec<serde_json::Value> = built
        .sources
        .iter()
        .map(|s| {
            serde_json::json!({
                "input": s.path.clone().unwrap_or_else(|| s.name.clone()),
                "source_id": s.id.to_string(),
                "sha256": s.sha256,
            })
        })
        .collect();
    let manifest = serde_json::to_vec_pretty(&built)?;
    let chunks = serde_json::to_vec_pretty(&ChunkSet::build(&run.graph, &report))?;
    let files = [
        EmbeddedFile {
            name: MANIFEST_FILE.into(),
            mime_type: "application/json".into(),
            bytes: manifest.clone(),
        },
        EmbeddedFile {
            name: CHUNKS_FILE.into(),
            mime_type: "application/json".into(),
            bytes: chunks.clone(),
        },
    ];
    // A renderer that wrote these exact attachments itself (pdfa stores them as
    // PDF/A-3 associated files) must not be rewritten.
    let embedded = if already_embedded(&bytes, &files) {
        Ok(None)
    } else {
        embed_files(&bytes, &files).map(Some)
    };
    let (bytes, sidecars) = match embedded {
        Ok(None) => (bytes, None),
        Ok(Some(embedded)) => (embedded, None),
        Err(e) => {
            report_diagnostic(
                sink,
                &Diagnostic::new(
                    DiagnosticCode::ManifestSidecar,
                    format!("could not embed manifest and chunks ({e}); writing sidecar files"),
                ),
                redactor,
                profile,
            );
            (bytes, Some((manifest, chunks)))
        }
    };
    // The published path is not known yet; `search::record` sets it.
    let index =
        index.then(|| anytopdf_index::Document::from_graph(staged, &bytes, &run.graph, &report));
    tag(
        ExitClass::Render,
        std::fs::write(staged, &bytes).context("save staged PDF"),
    )?;
    Ok(StagedDocument {
        path: staged.to_path_buf(),
        pages: report.pages,
        sources,
        sidecars,
        index,
    })
}

fn already_embedded(pdf: &[u8], files: &[EmbeddedFile]) -> bool {
    let Ok(present) = read_embedded_files(pdf) else {
        return false;
    };
    files.iter().all(|want| {
        present
            .iter()
            .any(|have| have.name == want.name && have.bytes == want.bytes)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anytopdf_core::*;
    use std::sync::Arc;

    fn descriptor(name: &str, kind: &str) -> PluginDescriptor {
        PluginDescriptor {
            name: name.into(),
            version: "1".into(),
            kind: kind.into(),
            extensions: vec![],
            mime_types: vec![],
            priority: 0,
        }
    }

    struct Text;
    impl Plugin for Text {
        fn descriptor(&self) -> PluginDescriptor {
            descriptor("test-text", "importer")
        }
    }
    impl Importer for Text {
        fn probe(&self, _: &SourceRecord) -> ProbeScore {
            ProbeScore::CERTAIN
        }
        fn import(&self, _: &JobContext, source: SourceRecord) -> anyhow::Result<ImportOutcome> {
            let text = std::fs::read_to_string(&source.path)?;
            Ok(ImportOutcome {
                units: vec![Unit::text(source.id, text)],
                source,
                warnings: vec![],
            })
        }
    }

    /// The PDF/A renderer, except that it fails on any document holding "BREAK".
    struct Fragile;
    impl Plugin for Fragile {
        fn descriptor(&self) -> PluginDescriptor {
            descriptor("fragile", "renderer")
        }
    }
    impl Renderer for Fragile {
        fn render(
            &self,
            ctx: &JobContext,
            graph: &DocumentGraph,
            output: &Path,
        ) -> anyhow::Result<RenderReport> {
            if graph.units.iter().any(|u| {
                u.visible_text
                    .as_deref()
                    .is_some_and(|t| t.contains("BREAK"))
            }) {
                anyhow::bail!("cannot draw this");
            }
            anytopdf_pdf::PdfARenderer::default().render(ctx, graph, output)
        }
    }

    fn pipeline() -> Pipeline {
        let mut registry = Registry::default();
        registry.register_importer(Arc::new(Text));
        registry.register_renderer(Arc::new(Fragile));
        Pipeline::new(registry)
    }

    #[test]
    fn a_source_the_renderer_cannot_draw_is_left_out_not_fatal() {
        let dir = tempfile::tempdir().unwrap();
        let paths: Vec<_> = ["a.txt", "bad.txt", "c.txt"]
            .iter()
            .map(|name| {
                let path = dir.path().join(name);
                let text = if *name == "bad.txt" { "BREAK" } else { "fine" };
                std::fs::write(&path, text).unwrap();
                path
            })
            .collect();
        let pipeline = pipeline();
        let mut run = pipeline.ingest(&paths, true).unwrap();
        let staged = run.context.workspace.join("out.pdf");
        let (doc, skipped) = stage_isolating(
            &pipeline,
            &mut run,
            ("fragile", false, false),
            &staged,
            &Redactor::default(),
            &mut None,
            Profile::Archive,
        )
        .unwrap();
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].code, DiagnosticCode::RenderFailed);
        assert!(skipped[0].input.as_ref().unwrap().ends_with("bad.txt"));
        assert_eq!(doc.sources.len(), 2);
        assert_eq!(run.graph.sources.len(), 2);
    }

    #[test]
    fn a_single_failing_source_still_fails() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.txt");
        std::fs::write(&path, "BREAK").unwrap();
        let pipeline = pipeline();
        let mut run = pipeline.ingest(&[path], true).unwrap();
        let staged = run.context.workspace.join("out.pdf");
        let result = stage_isolating(
            &pipeline,
            &mut run,
            ("fragile", false, false),
            &staged,
            &Redactor::default(),
            &mut None,
            Profile::Archive,
        );
        assert!(matches!(result, Err(e) if e.class == ExitClass::Render));
    }
}
