//! A small RFC 4180 reader for CSV and TSV: quoted fields with doubled quotes and
//! embedded line breaks, CRLF or LF rows, and the byte span of every row.
use std::ops::Range;

/// One row: its fields, the 1-based line it starts on and its bytes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Row {
    pub(crate) fields: Vec<String>,
    pub(crate) line: usize,
    pub(crate) span: Range<usize>,
}

/// The delimiter of `text`: tab for `.tsv`, else whichever of comma, semicolon and
/// tab splits the first line into the most fields (comma on a tie).
pub(crate) fn delimiter(text: &str, tsv: bool) -> char {
    if tsv {
        return '\t';
    }
    let first = text.lines().next().unwrap_or("");
    let mut best = (',', first.matches(',').count());
    for d in [';', '\t'] {
        let n = first.matches(d).count();
        if n > best.1 {
            best = (d, n);
        }
    }
    best.0
}

/// Split `text` into rows. Blank lines are skipped; a quote left open at the end
/// closes there.
pub(crate) fn parse(text: &str, delimiter: char) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut start = 0;
    let mut line = 1;
    let mut row_line = 1;
    let mut chars = text.char_indices().peekable();
    let mut finish =
        |fields: &mut Vec<String>, field: &mut String, end: usize, start: usize, row_line| {
            fields.push(std::mem::take(field));
            let blank = fields.len() == 1 && fields[0].is_empty();
            let row = std::mem::take(fields);
            if !blank {
                rows.push(Row {
                    fields: row,
                    line: row_line,
                    span: start..end,
                });
            }
        };
    while let Some((i, c)) = chars.next() {
        if quoted {
            match c {
                '"' if chars.peek().map(|(_, n)| *n) == Some('"') => {
                    field.push('"');
                    chars.next();
                }
                '"' => quoted = false,
                '\n' => {
                    line += 1;
                    field.push(c);
                }
                _ => field.push(c),
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => quoted = true,
            c if c == delimiter => fields.push(std::mem::take(&mut field)),
            '\r' if chars.peek().map(|(_, n)| *n) == Some('\n') => {}
            '\n' => {
                let end = if text[..i].ends_with('\r') { i - 1 } else { i };
                finish(&mut fields, &mut field, end, start, row_line);
                line += 1;
                start = i + 1;
                row_line = line;
            }
            _ => field.push(c),
        }
    }
    if start < text.len() || !fields.is_empty() || !field.is_empty() {
        finish(&mut fields, &mut field, text.len(), start, row_line);
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quoted_fields_keep_delimiters_quotes_and_line_breaks() {
        let text = "name,note\r\n\"Doe, Jane\",\"said \"\"hi\"\"\nthen left\"\r\n\r\nBob,plain\n";
        let rows = parse(text, ',');
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[1].fields, ["Doe, Jane", "said \"hi\"\nthen left"]);
        assert_eq!(rows[2].fields, ["Bob", "plain"]);
        assert_eq!((rows[0].line, rows[1].line, rows[2].line), (1, 2, 5));
        assert_eq!(&text[rows[2].span.clone()], "Bob,plain");
        assert_eq!(&text[rows[0].span.clone()], "name,note");
    }

    #[test]
    fn last_row_without_newline_and_empty_fields() {
        let rows = parse("a;;c", ';');
        assert_eq!(rows[0].fields, ["a", "", "c"]);
    }

    #[test]
    fn delimiter_is_sniffed_from_the_first_line() {
        assert_eq!(delimiter("a;b;c\n1;2;3", false), ';');
        assert_eq!(delimiter("a,b\n", false), ',');
        assert_eq!(delimiter("a\tb\tc", false), '\t');
        assert_eq!(delimiter("a,b", true), '\t');
    }
}
