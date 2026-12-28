use anyhow::Result;
use anytopdf_core::*;
use std::path::PathBuf;

pub(crate) fn subset_document_font(bytes: &[u8], graph: &DocumentGraph) -> Result<Vec<u8>> {
    use allsorts::{binary::read::ReadScope, font_data::FontData, subset};
    use std::collections::BTreeSet;

    // ASCII also covers generated labels, annotation kinds, timestamps and numbers.
    let mut characters: BTreeSet<char> = (' '..='~').collect();
    characters.insert('–');
    for (key, value) in &graph.metadata {
        characters.extend(key.chars());
        characters.extend(value.chars());
    }
    for source in &graph.sources {
        characters.extend(source.path.to_string_lossy().chars());
        for (key, value) in &source.metadata {
            characters.extend(key.chars());
            characters.extend(value.chars());
        }
    }
    for unit in &graph.units {
        if let Some(text) = &unit.visible_text {
            characters.extend(text.chars());
        }
        for annotation in &unit.annotations {
            characters.extend(annotation.text.chars());
            characters.extend(annotation.provider.chars());
        }
    }
    // The table of contents and page headers shorten long titles with an ellipsis,
    // and Office symbol bullets are drawn with their Unicode stand-ins.
    characters.insert('…');
    let stand_ins: Vec<char> = characters
        .iter()
        .flat_map(|c| symbol_substitutes(*c).iter().copied())
        .collect();
    characters.extend(stand_ins);
    let face = ttf_parser::Face::parse(bytes, 0)?;
    let mut glyphs = BTreeSet::from([0]);
    glyphs.extend(
        characters
            .into_iter()
            .filter_map(|ch| face.glyph_index(ch).map(|id| id.0)),
    );
    let font = ReadScope::new(bytes)
        .read::<FontData<'_>>()
        .map_err(|e| anyhow::anyhow!("read font for subsetting: {e:?}"))?;
    let provider = font
        .table_provider(0)
        .map_err(|e| anyhow::anyhow!("read font tables: {e:?}"))?;
    subset::subset(
        &provider,
        &glyphs.into_iter().collect::<Vec<_>>(),
        &subset::SubsetProfile::Pdf,
        subset::CmapTarget::Unicode,
    )
    .map_err(|e| anyhow::anyhow!("subset document font: {e:?}"))
}

/// DejaVu Sans, the PDF/A renderer's font when `ANYTOPDF_FONT` is unset, so its output
/// does not depend on the host's fonts. Licence: `fonts/LICENSE-DejaVu.txt`.
pub(crate) const BUNDLED_FONT: &[u8] = include_bytes!("../fonts/DejaVuSans.ttf");

/// The first `ANYTOPDF_FONT` entry, if any.
pub(crate) fn configured_font() -> Option<PathBuf> {
    env_fonts().into_iter().next()
}

pub(crate) fn find_system_font() -> Option<PathBuf> {
    if let Some(path) = configured_font() {
        return Some(path);
    }
    [
        "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\arial.ttf",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|p| p.exists())
}

/// `ANYTOPDF_FONT`, which may list several fonts separated like `PATH`.
fn env_fonts() -> Vec<PathBuf> {
    std::env::var_os("ANYTOPDF_FONT")
        .map(|v| {
            std::env::split_paths(&v)
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Fonts tried, in order, for characters the primary font lacks: the rest of
/// `ANYTOPDF_FONT`, then common system fonts for Arabic, Hebrew and CJK scripts.
pub(crate) fn find_fallback_fonts() -> Vec<PathBuf> {
    let mut fonts: Vec<PathBuf> = env_fonts().into_iter().skip(1).collect();
    fonts.extend(
        [
            // macOS
            "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
            "/System/Library/Fonts/PingFang.ttc",
            "/System/Library/Fonts/AppleSDGothicNeo.ttc",
            "/System/Library/Fonts/Supplemental/Arial.ttf",
            // Linux
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/noto/NotoSansArabic-Regular.ttf",
            "/usr/share/fonts/truetype/noto/NotoSansHebrew-Regular.ttf",
            "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
            "/usr/share/fonts/truetype/fonts-japanese-gothic.ttf",
            // Windows
            r"C:\Windows\Fonts\segoeui.ttf",
            r"C:\Windows\Fonts\msyh.ttc",
            r"C:\Windows\Fonts\YuGothR.ttc",
            r"C:\Windows\Fonts\malgun.ttf",
            r"C:\Windows\Fonts\arial.ttf",
        ]
        .into_iter()
        .map(PathBuf::from)
        .filter(|p| p.exists()),
    );
    fonts
}

/// Unicode stand-ins, best first, for the private-use codes that Word and
/// PowerPoint use for Symbol and Wingdings bullets.
pub(crate) fn symbol_substitutes(ch: char) -> &'static [char] {
    match ch {
        '\u{f0b7}' | '\u{f09f}' => &['\u{2022}', '*'], // Symbol bullet
        '\u{f0a7}' => &['\u{25aa}', '\u{2022}', '*'],  // Wingdings small square
        '\u{f06e}' => &['\u{25a0}', '\u{2022}', '*'],  // Wingdings black square
        '\u{f06f}' | '\u{f071}' => &['\u{25a1}', '\u{2022}', '*'], // Wingdings white square
        '\u{f076}' => &['\u{2756}', '\u{2022}', '*'],  // Wingdings diamond of four
        '\u{f0d8}' => &['\u{27a2}', '\u{25ba}', '>'],  // Wingdings arrowhead
        '\u{f0e0}' | '\u{f0e8}' => &['\u{2192}', '>'], // Wingdings arrow
        '\u{f0fc}' => &['\u{2713}', '\u{221a}', '*'],  // Wingdings check mark
        '\u{f0a8}' => &['\u{2666}', '\u{2022}', '*'],  // Symbol diamond
        '\u{f02d}' => &['\u{2212}', '-'],              // Symbol minus
        '\u{f0d2}' => &['\u{00ae}'],
        '\u{f0d3}' => &['\u{00a9}'],
        _ => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use printpdf::*;

    #[test]
    fn font_subset_retains_visible_and_metadata_characters() {
        let bytes = BuiltinFont::Helvetica.get_subset_font().bytes;
        let mut source = SourceRecord::new(PathBuf::from("résumé.txt"));
        source.metadata.insert("label".into(), "café".into());
        let graph = DocumentGraph {
            units: vec![Unit::text(source.id, "Résumé éàç".into())],
            sources: vec![source],
            ..Default::default()
        };
        let subset = subset_document_font(&bytes, &graph).unwrap();
        let original_face = ttf_parser::Face::parse(&bytes, 0).unwrap();
        let subset_face = ttf_parser::Face::parse(&subset, 0).unwrap();
        // The library's compact built-in fixture maps spaces to glyph zero.
        for ch in "Résuméeàçcafé.txtlabelSOURCE".chars() {
            assert!(
                original_face.glyph_index(ch).is_some(),
                "fixture lacks {ch}"
            );
            assert!(subset_face.glyph_index(ch).is_some(), "subset lost {ch}");
        }
        assert!(subset_face.number_of_glyphs() < original_face.number_of_glyphs());
    }
}
