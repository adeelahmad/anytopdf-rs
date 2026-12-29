//! The source tree behind the bookmarks and the table of contents, and the page plan
//! that lets the table of contents print page numbers before the pages exist.
use crate::layout::{TEXT_ROWS_PER_PAGE, flow_pages, flow_runs};
use anytopdf_core::*;
use std::collections::BTreeMap;

/// Graph metadata key: `on` puts a table of contents at the top of the PDF.
pub const TOC_KEY: &str = "anytopdf.toc";
/// Graph metadata key: `on` prints the source file name and page number on every page.
pub const PAGE_HEADER_KEY: &str = "anytopdf.page-header";

pub(crate) fn flag(graph: &DocumentGraph, key: &str) -> bool {
    graph.metadata.get(key).is_some_and(|v| v == "on")
}

/// The title a source is shown under: `outline.title`, else its file name.
pub(crate) fn source_title(source: &SourceRecord) -> String {
    source
        .metadata
        .get("outline.title")
        .filter(|t| !t.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| basename(&source.path))
}

#[derive(Debug, Default)]
pub(crate) struct Folder {
    pub(crate) children: Vec<Entry>,
}

#[derive(Debug)]
pub(crate) enum Entry {
    /// Title and first page (1-based).
    Source(String, usize),
    Folder(String, Folder),
}

impl Entry {
    pub(crate) fn first_page(&self) -> Option<usize> {
        match self {
            Entry::Source(_, first) => Some(*first),
            Entry::Folder(_, f) => f.children.iter().filter_map(Self::first_page).min(),
        }
    }
}

/// One entry per rendered source, in graph order. A source with `outline.folders`
/// (newline-separated, outermost first) is nested under those folders.
pub(crate) fn source_tree(graph: &DocumentGraph, unit_pages: &BTreeMap<Uuid, PageRange>) -> Folder {
    let mut root = Folder::default();
    for source in &graph.sources {
        let first = graph
            .units
            .iter()
            .filter(|u| u.source_id == source.id)
            .filter_map(|u| unit_pages.get(&u.id))
            .map(|r| r.first)
            .min();
        let Some(first) = first else { continue };
        let folders = source
            .metadata
            .get("outline.folders")
            .map(|f| {
                f.lines()
                    .map(str::trim)
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let mut folder = &mut root;
        for name in folders {
            let at = match folder
                .children
                .iter()
                .position(|c| matches!(c, Entry::Folder(n, _) if n == name))
            {
                Some(at) => at,
                None => {
                    folder
                        .children
                        .push(Entry::Folder(name.to_string(), Folder::default()));
                    folder.children.len() - 1
                }
            };
            let Entry::Folder(_, inner) = &mut folder.children[at] else {
                unreachable!("position matched a folder")
            };
            folder = inner;
        }
        folder
            .children
            .push(Entry::Source(source_title(source), first));
    }
    root
}

/// One table of contents line.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TocRow {
    pub(crate) depth: usize,
    pub(crate) title: String,
    /// First page (1-based) of the entry.
    pub(crate) page: usize,
    pub(crate) folder: bool,
}

pub(crate) fn toc_rows(tree: &Folder) -> Vec<TocRow> {
    fn walk(folder: &Folder, depth: usize, out: &mut Vec<TocRow>) {
        for entry in &folder.children {
            let Some(page) = entry.first_page() else {
                continue;
            };
            match entry {
                Entry::Source(title, _) => out.push(TocRow {
                    depth,
                    title: title.clone(),
                    page,
                    folder: false,
                }),
                Entry::Folder(name, inner) => {
                    out.push(TocRow {
                        depth,
                        title: name.clone(),
                        page,
                        folder: true,
                    });
                    walk(inner, depth + 1, out);
                }
            }
        }
    }
    let mut out = Vec::new();
    walk(tree, 0, &mut out);
    out
}

/// Rows the table of contents adds before its entries: the heading and a blank line.
pub(crate) const TOC_HEAD_ROWS: usize = 2;

/// Pages the table of contents takes for `rows` entries.
pub(crate) fn toc_page_count(rows: usize) -> usize {
    (rows + TOC_HEAD_ROWS).div_ceil(TEXT_ROWS_PER_PAGE)
}

/// The pages each unit will occupy, counted from page 1, without drawing anything:
/// a visual unit takes one page and a text run takes as many as its layout needs.
/// Rendering follows the same layout, so the plan matches the drawn pages.
pub(crate) fn plan_pages(
    units: &[Unit],
    measure: &impl Fn(char) -> f32,
) -> BTreeMap<Uuid, PageRange> {
    let mut pages = 0;
    let mut out = BTreeMap::new();
    for run in flow_runs(units) {
        let unit = &units[run.start];
        if unit.visual_path.is_some() {
            pages += 1;
            out.insert(
                unit.id,
                PageRange {
                    first: pages,
                    last: pages,
                },
            );
        } else if unit.visible_text.is_some() {
            let run_units: Vec<&Unit> = units[run].iter().collect();
            let layout = flow_pages(&run_units, measure);
            for (unit, (first, last)) in run_units.iter().zip(&layout.unit_pages) {
                out.insert(
                    unit.id,
                    PageRange {
                        first: pages + first + 1,
                        last: pages + last + 1,
                    },
                );
            }
            pages += layout.pages.len();
        }
    }
    out
}

/// Shift every page range by `offset` pages.
pub(crate) fn offset_pages(
    pages: &BTreeMap<Uuid, PageRange>,
    offset: usize,
) -> BTreeMap<Uuid, PageRange> {
    pages
        .iter()
        .map(|(id, r)| {
            (
                *id,
                PageRange {
                    first: r.first + offset,
                    last: r.last + offset,
                },
            )
        })
        .collect()
}

/// Shorten `text` with an ellipsis until `width(text)` fits `max`.
pub(crate) fn fit(text: &str, max: f32, width: &impl Fn(&str) -> f32) -> String {
    if width(text) <= max {
        return text.to_string();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let candidate: String = chars.iter().collect::<String>() + "…";
        if width(&candidate) <= max {
            return candidate;
        }
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn source(path: &str, folders: &str) -> SourceRecord {
        let mut s = SourceRecord::new(PathBuf::from(path));
        if !folders.is_empty() {
            s.metadata.insert("outline.folders".into(), folders.into());
        }
        s
    }

    #[test]
    fn rows_nest_sources_under_folders_with_first_pages() {
        let a = source("/r/top.png", "");
        let b = source("/r/x/one.md", "x");
        let c = source("/r/x/y/two.txt", "x\ny");
        let units: Vec<Unit> = [&a, &b, &c]
            .iter()
            .map(|s| Unit::text(s.id, "t".into()))
            .collect();
        let pages: BTreeMap<Uuid, PageRange> = units
            .iter()
            .enumerate()
            .map(|(i, u)| {
                (
                    u.id,
                    PageRange {
                        first: i + 1,
                        last: i + 1,
                    },
                )
            })
            .collect();
        let graph = DocumentGraph {
            sources: vec![a, b, c],
            units,
            metadata: Default::default(),
        };
        let rows = toc_rows(&source_tree(&graph, &pages));
        let got: Vec<(usize, &str, usize, bool)> = rows
            .iter()
            .map(|r| (r.depth, r.title.as_str(), r.page, r.folder))
            .collect();
        assert_eq!(
            got,
            vec![
                (0, "top.png", 1, false),
                (0, "x", 2, true),
                (1, "one.md", 2, false),
                (1, "y", 3, true),
                (2, "two.txt", 3, false),
            ]
        );
    }

    #[test]
    fn plan_counts_one_page_per_visual_and_laid_out_text_pages() {
        let s = SourceRecord::new(PathBuf::from("/r/a"));
        let long = "line\n".repeat(TEXT_ROWS_PER_PAGE + 3);
        let units = vec![
            Unit::visual(s.id, PathBuf::from("/r/a.png")),
            Unit::text(s.id, long),
            Unit::visual(s.id, PathBuf::from("/r/b.png")),
        ];
        let plan = plan_pages(&units, &|_| 0.5);
        let ranges: Vec<(usize, usize)> = units
            .iter()
            .map(|u| (plan[&u.id].first, plan[&u.id].last))
            .collect();
        assert_eq!(ranges, vec![(1, 1), (2, 3), (4, 4)]);
    }

    #[test]
    fn toc_pages_include_the_heading_rows() {
        assert_eq!(toc_page_count(0), 1);
        assert_eq!(toc_page_count(TEXT_ROWS_PER_PAGE - TOC_HEAD_ROWS), 1);
        assert_eq!(toc_page_count(TEXT_ROWS_PER_PAGE - TOC_HEAD_ROWS + 1), 2);
    }

    #[test]
    fn fit_truncates_with_an_ellipsis() {
        let width = |s: &str| s.chars().count() as f32;
        assert_eq!(fit("short", 10.0, &width), "short");
        assert_eq!(fit("a very long title", 6.0, &width), "a ver…");
    }
}
