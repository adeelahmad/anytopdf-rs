//! `--volume-pages`: splits a very large output into several PDFs ("volumes") of
//! about that many pages, so the renderer only ever holds one volume in memory.
//! Files are never split across volumes.

use anytopdf_core::{DocumentGraph, Unit};
use std::path::{Path, PathBuf};

/// One output to render: its folder group name (if any), its volume number when
/// the output was split, and its graph.
pub(super) type Part = (Option<String>, Option<usize>, DocumentGraph);

/// Characters of visible text that roughly fill one page.
const CHARS_PER_PAGE: usize = 3000;

/// Rough page count of one unit: an image or frame is one page, text fills a
/// page per few thousand characters.
fn estimated_pages(unit: &Unit) -> usize {
    match (&unit.visual_path, &unit.visible_text) {
        (Some(_), _) => 1,
        (None, Some(text)) => text.chars().count().div_ceil(CHARS_PER_PAGE).max(1),
        (None, None) => 0,
    }
}

/// Splits each document into volumes of about `max_pages` pages, cutting only
/// between sources; a document that fits stays one unnumbered part.
pub(super) fn split(
    docs: Vec<(Option<String>, DocumentGraph)>,
    max_pages: Option<usize>,
) -> Vec<Part> {
    let Some(max) = max_pages.filter(|m| *m > 0) else {
        return docs.into_iter().map(|(n, g)| (n, None, g)).collect();
    };
    let mut parts = Vec::new();
    for (name, doc) in docs {
        let mut volumes: Vec<Vec<Unit>> = vec![Vec::new()];
        let mut pages = 0;
        let mut last_source = None;
        for unit in doc.units {
            if last_source != Some(unit.source_id) && pages >= max {
                volumes.push(Vec::new());
                pages = 0;
            }
            last_source = Some(unit.source_id);
            pages += estimated_pages(&unit);
            volumes.last_mut().expect("one volume").push(unit);
        }
        let numbered = volumes.len() > 1;
        for (i, units) in volumes.into_iter().enumerate() {
            let sources = doc
                .sources
                .iter()
                .filter(|s| units.iter().any(|u| u.source_id == s.id))
                .cloned()
                .collect();
            let graph = DocumentGraph {
                sources,
                units,
                metadata: doc.metadata.clone(),
            };
            parts.push((name.clone(), numbered.then_some(i + 1), graph));
        }
    }
    parts
}

/// `archive.pdf` as volume 3: `archive-003.pdf`.
pub(super) fn volume_path(base: &Path, volume: Option<usize>) -> PathBuf {
    let Some(n) = volume else {
        return base.to_path_buf();
    };
    let stem = base.file_stem().unwrap_or_default().to_string_lossy();
    let name = match base.extension() {
        Some(ext) => format!("{stem}-{n:03}.{}", ext.to_string_lossy()),
        None => format!("{stem}-{n:03}"),
    };
    base.with_file_name(name)
}

/// Where each staged part is published: `split_dir/<name>.pdf` per folder group,
/// or the single output path, numbered per volume. Paths already in `taken` (or on
/// disk, without `overwrite`) get the next free name.
pub(super) fn output_paths(
    labels: &[(Option<String>, Option<usize>)],
    split_dir: Option<&Path>,
    single: Option<&Path>,
    mut taken: Vec<PathBuf>,
    overwrite: bool,
) -> anyhow::Result<Vec<PathBuf>> {
    let dir = split_dir.map(std::path::absolute).transpose()?;
    let mut paths = Vec::new();
    for (name, volume) in labels {
        let path = match (&dir, single) {
            (Some(dir), _) => {
                let base = dir.join(format!("{}.pdf", name.as_deref().unwrap_or_default()));
                crate::naming::next_free(&volume_path(&base, *volume), &taken, !overwrite)?
            }
            // The unnumbered single output was already checked by the caller.
            (None, Some(out)) if volume.is_none() => out.to_path_buf(),
            (None, Some(out)) => {
                crate::naming::next_free(&volume_path(out, *volume), &taken, !overwrite)?
            }
            (None, None) => continue,
        };
        taken.push(crate::naming::resolve(&path)?);
        paths.push(path);
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use anytopdf_core::SourceRecord;

    fn doc(images_per_source: &[usize]) -> DocumentGraph {
        let mut graph = DocumentGraph::default();
        for (i, n) in images_per_source.iter().enumerate() {
            let source = SourceRecord::new(PathBuf::from(format!("/in/{i}.pdf")));
            for k in 0..*n {
                graph.units.push(Unit::visual(
                    source.id,
                    PathBuf::from(format!("/w/{i}-{k}.png")),
                ));
            }
            graph.sources.push(source);
        }
        graph
    }

    fn sizes(parts: &[Part]) -> Vec<(Option<usize>, usize, usize)> {
        parts
            .iter()
            .map(|(_, v, g)| (*v, g.sources.len(), g.units.len()))
            .collect()
    }

    #[test]
    fn off_or_fitting_keeps_one_unnumbered_part() {
        let parts = split(vec![(None, doc(&[3, 4]))], None);
        assert_eq!(sizes(&parts), [(None, 2, 7)]);
        let parts = split(vec![(None, doc(&[3, 4]))], Some(10));
        assert_eq!(sizes(&parts), [(None, 2, 7)]);
    }

    #[test]
    fn volumes_cut_between_sources_and_never_inside_one() {
        // 3 + 4 reaches 5 only after the second source; the 9-page source stays whole.
        let parts = split(vec![(Some("docs".into()), doc(&[3, 4, 9, 1]))], Some(5));
        assert_eq!(
            sizes(&parts),
            [(Some(1), 2, 7), (Some(2), 1, 9), (Some(3), 1, 1)]
        );
        assert!(parts.iter().all(|(n, _, _)| n.as_deref() == Some("docs")));
        for (_, _, g) in &parts {
            assert!(g.units.iter().all(|u| g.source(u.source_id).is_some()));
        }
    }

    #[test]
    fn long_text_counts_as_several_pages() {
        let source = SourceRecord::new(PathBuf::from("/in/a.txt"));
        let unit = Unit::text(source.id, "x".repeat(CHARS_PER_PAGE * 2 + 1));
        assert_eq!(estimated_pages(&unit), 3);
        assert_eq!(estimated_pages(&Unit::text(source.id, String::new())), 1);
    }

    #[test]
    fn output_paths_number_volumes_and_skip_taken_names() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("archive.pdf");
        std::fs::write(dir.path().join("archive-002.pdf"), b"old").unwrap();
        let labels = [(None, Some(1)), (None, Some(2))];
        let paths = output_paths(&labels, None, Some(&out), Vec::new(), false).unwrap();
        assert_eq!(paths[0], dir.path().join("archive-001.pdf"));
        assert_ne!(
            paths[1],
            dir.path().join("archive-002.pdf"),
            "existing file kept"
        );
        let paths = output_paths(&labels, None, Some(&out), Vec::new(), true).unwrap();
        assert_eq!(paths[1], dir.path().join("archive-002.pdf"));
        let one = output_paths(&[(None, None)], None, Some(&out), Vec::new(), false).unwrap();
        assert_eq!(one, [out]);
        let grouped = [(Some("Ali".to_string()), Some(2))];
        let paths = output_paths(&grouped, Some(dir.path()), None, Vec::new(), false).unwrap();
        assert_eq!(
            paths[0].file_name().unwrap(),
            std::ffi::OsStr::new("Ali-002.pdf")
        );
    }

    #[test]
    fn volume_paths_number_with_three_digits() {
        let base = Path::new("/out/archive.pdf");
        assert_eq!(volume_path(base, None), base);
        assert_eq!(
            volume_path(base, Some(3)),
            Path::new("/out/archive-003.pdf")
        );
        assert_eq!(volume_path(Path::new("x"), Some(12)), Path::new("x-012"));
    }
}
