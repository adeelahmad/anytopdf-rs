//! The table of contents and the page header of the PDF/A renderer.
use super::*;

/// What a page header shows: the label on the left and the page number on the right.
pub(super) struct Header<'a> {
    pub(super) font: &'a FontSet,
    pub(super) label: Option<String>,
    pub(super) number: usize,
}

impl Header<'_> {
    /// Draw the header, tagged as a pagination artifact so it stays out of the
    /// reading order. Does nothing when page headers are off.
    pub(super) fn draw(&self, surface: &mut Surface, page_w: f32, baseline: f32) {
        let Some(label) = &self.label else { return };
        let font = self.font;
        let margin = (page_w * 0.04).clamp(6.0, TEXT_MARGIN_MM * PT_PER_MM);
        let number = self.number.to_string();
        let number_w = font.width(&number) * HEADER_FONT_PT;
        let room = page_w - 2.0 * margin - number_w - HEADER_FONT_PT;
        let label = fit(label, room.max(0.0), &|t| font.width(t) * HEADER_FONT_PT);
        surface.start_tagged(ContentTag::Artifact(Artifact::with_kind(
            ArtifactType::Header,
        )));
        surface.set_fill(Some(visible_fill()));
        font.draw(
            surface,
            Point::from_xy(margin, baseline),
            HEADER_FONT_PT,
            &label,
        );
        font.draw(
            surface,
            Point::from_xy(page_w - margin - number_w, baseline),
            HEADER_FONT_PT,
            &number,
        );
        surface.end_tagged();
    }
}

impl<'a> Builder<'a> {
    /// Draw the table of contents on `pages` pages: a "Contents" heading, then one
    /// line per folder and source with its first page, each line linking to it.
    pub(super) fn toc(&mut self, rows: &[TocRow], pages: usize) {
        let font = self.font;
        if let Some(label) = &mut self.header {
            *label = "Contents".into();
        }
        let (page_w, page_h) = (TEXT_PAGE_W_MM * PT_PER_MM, TEXT_PAGE_H_MM * PT_PER_MM);
        let left = TEXT_MARGIN_MM * PT_PER_MM;
        let right = page_w - left;
        let top = TEXT_MARGIN_MM * PT_PER_MM;
        let mut toc = TagGroup::new(Tag::TOC);
        let mut heading = None;
        let mut lines: Vec<Option<&TocRow>> = vec![None; TOC_HEAD_ROWS];
        lines.extend(rows.iter().map(Some));
        for (n, chunk) in lines.chunks(TEXT_ROWS_PER_PAGE).enumerate() {
            let header = self.header_of();
            let mut page = new_page(&mut self.doc, page_w, page_h);
            let mut surface = page.surface();
            header.draw(&mut surface, page_w, top * 0.6);
            surface.set_fill(Some(visible_fill()));
            let mut links = Vec::new();
            for (i, line) in chunk.iter().enumerate() {
                let y = top + TEXT_LINE_PT * i as f32;
                let Some(row) = line else {
                    if n == 0 && i == 0 {
                        heading = span(
                            &mut surface,
                            font,
                            Point::from_xy(left, y),
                            TEXT_FONT_PT,
                            "Contents",
                        );
                    }
                    continue;
                };
                let indent = left + TOC_INDENT_PT * row.depth as f32;
                let number = row.page.to_string();
                let number_w = font.width(&number) * TEXT_FONT_PT;
                let room = right - indent - number_w - TEXT_FONT_PT;
                let title = fit(&row.title, room.max(0.0), &|t| font.width(t) * TEXT_FONT_PT);
                let title_id = span(
                    &mut surface,
                    font,
                    Point::from_xy(indent, y),
                    TEXT_FONT_PT,
                    &title,
                );
                let number_id = span(
                    &mut surface,
                    font,
                    Point::from_xy(right - number_w, y),
                    TEXT_FONT_PT,
                    &number,
                );
                links.push((row, indent, y, title_id, number_id));
            }
            surface.finish();
            for (row, indent, y, title_id, number_id) in links {
                let rect = krilla::geom::Rect::from_ltrb(
                    indent,
                    y - TEXT_FONT_PT,
                    right,
                    y + TEXT_LINE_PT - TEXT_FONT_PT,
                );
                let mut children: Vec<Node> = [title_id, number_id]
                    .into_iter()
                    .flatten()
                    .map(Node::from)
                    .collect();
                if let Some(rect) = rect {
                    let target = Target::Destination(Destination::Xyz(XyzDestination::new(
                        row.page - 1,
                        Point::from_xy(0.0, 0.0),
                    )));
                    let alt = format!("{}, page {}", row.title, row.page);
                    children.push(Node::from(page.add_tagged_annotation(
                        PdfAnnotation::new_link(LinkAnnotation::new(rect, target), Some(alt)),
                    )));
                }
                let link = TagGroup::with_children(Tag::Link, children);
                let reference = TagGroup::with_children(Tag::Reference, vec![link.into()]);
                toc.push(TagGroup::with_children(Tag::TOCI, vec![reference.into()]));
            }
            page.finish();
            self.pages += 1;
        }
        debug_assert_eq!(self.pages, pages, "table of contents page count");
        let mut section = TagGroup::new(Tag::Section);
        if let Some(id) = heading {
            section.push(TagGroup::with_children(
                Tag::Hn(NonZeroU16::MIN, Some("Contents".into())),
                vec![id.into()],
            ));
        }
        section.push(toc);
        self.tree.push(section);
    }
}
