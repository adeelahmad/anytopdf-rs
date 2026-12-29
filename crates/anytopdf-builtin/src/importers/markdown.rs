//! Markdown files. By default the document becomes readable text without its
//! markup (headings, list bullets and link targets kept); with `[html] render` it is
//! turned into styled HTML and printed like an HTML page, so headings, lists, tables
//! and code keep their formatting and the printed text stays searchable.
use super::html::render_file;
use super::office::file_url;
use crate::chrome_path;
use anyhow::{Context, Result};
use anytopdf_core::*;
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::fs;
use std::path::Path;

pub struct MarkdownImporter {
    render: bool,
}

impl MarkdownImporter {
    pub fn new(render: bool) -> Self {
        Self { render }
    }
}

const EXTENSIONS: [&str; 5] = ["md", "markdown", "mdown", "mkd", "mkdn"];

fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
}

impl Plugin for MarkdownImporter {
    fn descriptor(&self) -> PluginDescriptor {
        PluginDescriptor {
            name: "markdown".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            kind: "importer".into(),
            extensions: EXTENSIONS.iter().map(|e| e.to_string()).collect(),
            mime_types: vec!["text/markdown".into()],
            priority: 35,
        }
    }
}

impl Importer for MarkdownImporter {
    fn probe(&self, source: &SourceRecord) -> ProbeScore {
        let ext = source
            .path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if EXTENSIONS.contains(&ext.as_str()) {
            ProbeScore::EXTENSION
        } else {
            ProbeScore::NONE
        }
    }

    fn import(&self, ctx: &JobContext, mut source: SourceRecord) -> Result<ImportOutcome> {
        let bytes =
            fs::read(&source.path).with_context(|| format!("read {}", source.path.display()))?;
        let name = basename(&source.path);
        let mut warnings = Vec::new();
        let markdown = match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(e) => {
                warnings.push(
                    Diagnostic::new(
                        DiagnosticCode::LossyDecode,
                        format!("{name} is not valid UTF-8; invalid bytes were replaced"),
                    )
                    .to_string(),
                );
                String::from_utf8_lossy(e.as_bytes()).into_owned()
            }
        };
        let (text, title) = readable_text(&markdown);
        if let Some(title) = title {
            source.metadata.insert("markdown.title".into(), title);
        }
        if self.render {
            let rendered = write_html(ctx, &source, &markdown)
                .map_err(|e| (DiagnosticCode::ProviderFailed, format!("{e:#}")))
                .and_then(|page| render_file(ctx, &source, &page, chrome_path()));
            match rendered {
                Ok(units) => {
                    return Ok(ImportOutcome {
                        units,
                        source,
                        warnings,
                    });
                }
                Err((code, why)) => warnings.push(
                    Diagnostic::new(
                        code,
                        format!("{name} was imported as text without page images: {why}"),
                    )
                    .to_string(),
                ),
            }
        }
        Ok(ImportOutcome {
            units: vec![Unit::text(source.id, text)],
            source,
            warnings,
        })
    }
}

/// A print stylesheet for rendered Markdown: readable body text, ruled tables and
/// shaded code, nothing loaded from the network.
const STYLE: &str = "@page{size:A4;margin:18mm}\
body{font-family:-apple-system,'Segoe UI',Helvetica,Arial,sans-serif;font-size:11pt;\
line-height:1.5;color:#1f2328}\
h1,h2{border-bottom:1px solid #d8dee4;padding-bottom:.2em}\
code,pre{font-family:ui-monospace,Menlo,Consolas,monospace;font-size:9.5pt;\
background:#f4f6f8;border-radius:4px}code{padding:.1em .3em}\
pre{padding:.8em;white-space:pre-wrap;word-break:break-word}pre code{padding:0}\
table{border-collapse:collapse;margin:.6em 0}th,td{border:1px solid #d0d7de;\
padding:.3em .6em;text-align:left}th{background:#f4f6f8}\
blockquote{margin:0;padding:0 1em;color:#59636e;border-left:.25em solid #d0d7de}\
img{max-width:100%}a{color:#0969da}\
li:has(>input[type=checkbox]){list-style:none}\
li>input[type=checkbox]{margin:0 .4em 0 -1.2em}";

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The Markdown as one standalone HTML document. Relative images and links resolve
/// against the Markdown file's folder.
pub(crate) fn to_html(markdown: &str, title: &str, base: Option<&str>) -> String {
    let mut body = String::new();
    pulldown_cmark::html::push_html(&mut body, Parser::new_ext(markdown, options()));
    let base = base
        .map(|b| format!("<base href=\"{}\">", escape(b)))
        .unwrap_or_default();
    format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\">{base}<title>{}</title>\
         <style>{STYLE}</style></head><body>{body}</body></html>",
        escape(title)
    )
}

fn write_html(
    ctx: &JobContext,
    source: &SourceRecord,
    markdown: &str,
) -> Result<std::path::PathBuf> {
    let dir = ctx.workspace.join(format!("markdown-{}", source.id));
    fs::create_dir_all(&dir).context("create the Markdown render folder")?;
    let folder = fs::canonicalize(&source.path)
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    let base = folder.map(|f| {
        let mut url = file_url(&f);
        if !url.ends_with('/') {
            url.push('/');
        }
        url
    });
    let title = source
        .metadata
        .get("markdown.title")
        .cloned()
        .unwrap_or_else(|| basename(&source.path));
    let page = dir.join("page.html");
    fs::write(&page, to_html(markdown, &title, base.as_deref()))
        .context("write the Markdown page")?;
    Ok(page)
}

/// Readable text without Markdown syntax, and the first heading as the title.
/// Headings and paragraphs are separated by blank lines, list items start with a
/// bullet or their number, links keep their target in brackets, images show their
/// alternative text, table cells are separated by `|` and code blocks stay verbatim.
pub(crate) fn readable_text(markdown: &str) -> (String, Option<String>) {
    let mut out = String::new();
    let mut title: Option<String> = None;
    let mut heading: Option<String> = None;
    let mut lists: Vec<Option<u64>> = Vec::new();
    let mut links: Vec<String> = Vec::new();
    let mut in_image = false;
    let block_break = |out: &mut String| {
        let trimmed = out.trim_end_matches(' ').len();
        out.truncate(trimmed);
        if !out.is_empty() && !out.ends_with("\n\n") {
            out.push_str(if out.ends_with('\n') { "\n" } else { "\n\n" });
        }
    };
    for event in Parser::new_ext(markdown, options()) {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                block_break(&mut out);
                if level == HeadingLevel::H1 && title.is_none() {
                    heading = Some(String::new());
                }
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some(h) = heading.take() {
                    title = Some(h.trim().to_string()).filter(|t| !t.is_empty());
                }
                block_break(&mut out);
            }
            Event::Start(Tag::Paragraph | Tag::BlockQuote(_) | Tag::Table(_)) => {
                if !out.ends_with('\n') || lists.is_empty() {
                    block_break(&mut out);
                }
            }
            Event::End(TagEnd::Paragraph | TagEnd::BlockQuote(_) | TagEnd::Table) => {
                if lists.is_empty() {
                    block_break(&mut out);
                }
            }
            Event::Start(Tag::CodeBlock(_)) => block_break(&mut out),
            Event::End(TagEnd::CodeBlock) => block_break(&mut out),
            Event::Start(Tag::List(start)) => {
                if lists.is_empty() {
                    block_break(&mut out);
                }
                lists.push(start);
            }
            Event::End(TagEnd::List(_)) => {
                lists.pop();
                if lists.is_empty() {
                    block_break(&mut out);
                }
            }
            Event::Start(Tag::Item) => {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(&"  ".repeat(lists.len().saturating_sub(1)));
                match lists.last_mut() {
                    Some(Some(n)) => {
                        out.push_str(&format!("{n}. "));
                        *n += 1;
                    }
                    _ => out.push_str("• "),
                }
            }
            Event::TaskListMarker(done) => out.push_str(if done { "[x] " } else { "[ ] " }),
            Event::Start(Tag::Link { dest_url, .. }) => links.push(dest_url.to_string()),
            Event::End(TagEnd::Link) => {
                if let Some(url) = links
                    .pop()
                    .filter(|u| !u.is_empty() && !out.ends_with(u.as_str()))
                {
                    out.push_str(&format!(" ({url})"));
                }
            }
            Event::Start(Tag::Image { .. }) => {
                in_image = true;
                out.push_str("[image: ");
            }
            Event::End(TagEnd::Image) => {
                in_image = false;
                out.push(']');
            }
            Event::End(TagEnd::TableHead | TagEnd::TableRow) => out.push('\n'),
            Event::End(TagEnd::TableCell) => out.push_str(" | "),
            Event::Text(t) | Event::Code(t) => {
                if let Some(h) = &mut heading {
                    h.push_str(&t);
                }
                out.push_str(&t);
            }
            Event::SoftBreak => out.push(if in_image { ' ' } else { '\n' }),
            Event::HardBreak => out.push('\n'),
            Event::Rule => {
                block_break(&mut out);
                out.push_str("———");
                block_break(&mut out);
            }
            Event::Html(h) | Event::InlineHtml(h) => {
                out.push_str(crate::html_to_text(&h).text.trim());
            }
            _ => {}
        }
    }
    let text = out
        .lines()
        .map(|l| l.trim_end_matches([' ', '|']).trim_end())
        .collect::<Vec<_>>()
        .join("\n");
    (text.trim().to_string(), title)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readable_text_drops_markup_but_keeps_structure() {
        let md = "# Trip notes\n\nWe *finally* went to **Hobart**.\n\n\
                  - pack [maps](https://maps.example)\n- book `ferry`\n  1. early\n  2. late\n\n\
                  | Day | Plan |\n|---|---|\n| 1 | Museum |\n\n```\nlet x = 1;\n```\n\n\
                  - [x] done\n\n![view](view.jpg)\n";
        let (text, title) = readable_text(md);
        assert_eq!(title.as_deref(), Some("Trip notes"));
        assert!(
            text.starts_with("Trip notes\n\nWe finally went to Hobart."),
            "{text}"
        );
        assert!(
            text.contains("• pack maps (https://maps.example)"),
            "{text}"
        );
        assert!(text.contains("• book ferry"), "{text}");
        assert!(text.contains("  1. early\n  2. late"), "{text}");
        assert!(text.contains("Day | Plan\n1 | Museum"), "{text}");
        assert!(text.contains("let x = 1;"), "{text}");
        assert!(text.contains("• [x] done"), "{text}");
        assert!(text.contains("[image: view]"), "{text}");
        assert!(!text.contains('#') && !text.contains("**"), "{text}");
    }

    #[test]
    fn html_page_is_standalone_and_escapes_the_title() {
        let html = to_html(
            "# A <b>\n\n|a|b|\n|-|-|\n|1|2|\n",
            "A <b>",
            Some("file:///notes/"),
        );
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(html.contains("<title>A &lt;b&gt;</title>"));
        assert!(html.contains("<base href=\"file:///notes/\">"));
        assert!(html.contains("<table>"));
        assert!(!html.contains("http://") && !html.contains("https://"));
    }

    #[test]
    fn markdown_extensions_probe_and_render_falls_back_to_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.markdown");
        fs::write(&path, "# Notes\n\nhello **world**\n").unwrap();
        let source = SourceRecord::new(path);
        let importer = MarkdownImporter::new(false);
        assert_eq!(importer.probe(&source), ProbeScore::EXTENSION);
        let ctx = JobContext {
            workspace: dir.path().into(),
            quiet: true,
        };
        let outcome = importer.import(&ctx, source).unwrap();
        assert_eq!(
            outcome.units[0].visible_text.as_deref(),
            Some("Notes\n\nhello world")
        );
        assert_eq!(outcome.source.metadata["markdown.title"], "Notes");
    }

    #[test]
    fn render_prints_formatted_pages_when_a_browser_is_installed() {
        let (Some(chrome), Ok(_)) = (chrome_path(), which::which("pdftoppm")) else {
            eprintln!("skipped: needs Chrome/Chromium and pdftoppm");
            return;
        };
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.md");
        fs::write(&path, "# Rendered heading\n\n- alpha item\n- beta item\n").unwrap();
        let source = SourceRecord::new(path);
        let ctx = JobContext {
            workspace: dir.path().into(),
            quiet: true,
        };
        let page = write_html(&ctx, &source, &fs::read_to_string(&source.path).unwrap()).unwrap();
        let units = render_file(&ctx, &source, &page, Some(chrome)).unwrap();
        assert!(!units.is_empty());
        let words: String = units[0]
            .annotations
            .iter()
            .map(|a| a.text.clone())
            .collect::<Vec<_>>()
            .join(" ");
        assert!(
            words.contains("Rendered") && words.contains("alpha"),
            "{words}"
        );
        assert!(!words.contains('#'), "{words}");
    }
}
