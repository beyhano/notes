//! CSV parser producing the shared document IR as a read-only table.
//!
//! The first non-empty row becomes the table header and remaining rows become
//! body rows. Delimiters are auto-detected (comma, semicolon, or tab), RFC 4180
//! quoting and line endings are supported, and non-UTF-8 input falls back to
//! Windows-1254 (common for Turkish Excel exports). Parsing is capped at
//! [`MAX_CSV_ROWS`] total rows (including the header) and
//! [`MAX_CSV_COLUMNS`] columns to keep large previews responsive.

use encoding_rs::WINDOWS_1254;

use crate::document::{Block, Document, Inline};
use crate::error::Result;

/// Maximum number of rows kept, including the header row.
pub const MAX_CSV_ROWS: usize = 2000;

/// Maximum number of columns kept per row.
pub const MAX_CSV_COLUMNS: usize = 100;

const DELIMITERS: [char; 3] = [',', ';', '\t'];

fn decode_bytes(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_string(),
        Err(_) => WINDOWS_1254.decode(bytes).0.into_owned(),
    }
}

/// Detects the delimiter from the first non-empty logical line (quoted
/// newlines do not end the line). Ties prefer comma, then semicolon, then tab.
fn detect_delimiter(text: &str) -> char {
    let mut counts = [0usize; 3];
    let mut in_quotes = false;
    let mut at_field_start = true;
    let mut line_has_content = false;
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if in_quotes {
            line_has_content = true;
            if ch == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                } else {
                    in_quotes = false;
                }
            }
            continue;
        }
        match ch {
            '"' if at_field_start => {
                in_quotes = true;
                at_field_start = false;
                line_has_content = true;
            }
            '\r' | '\n' => {
                if ch == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                if line_has_content {
                    break;
                }
                at_field_start = true;
            }
            ',' => {
                counts[0] += 1;
                at_field_start = true;
                line_has_content = true;
            }
            ';' => {
                counts[1] += 1;
                at_field_start = true;
                line_has_content = true;
            }
            '\t' => {
                counts[2] += 1;
                at_field_start = true;
                line_has_content = true;
            }
            other => {
                at_field_start = false;
                if !other.is_whitespace() {
                    line_has_content = true;
                }
            }
        }
    }
    let mut best = 0;
    for index in 1..DELIMITERS.len() {
        if counts[index] > counts[best] {
            best = index;
        }
    }
    DELIMITERS[best]
}

fn parse_rows(text: &str, delimiter: char) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut at_field_start = true;
    let mut quote_closed = false;
    let mut row_open = false;
    let mut chars = text.chars().peekable();

    let push_char = |field: &mut String, row_len: usize, ch: char| {
        if row_len < MAX_CSV_COLUMNS {
            field.push(ch);
        }
    };

    while let Some(ch) = chars.next() {
        if in_quotes {
            row_open = true;
            match ch {
                '"' => {
                    if chars.peek() == Some(&'"') {
                        chars.next();
                        push_char(&mut field, row.len(), '"');
                    } else {
                        in_quotes = false;
                        quote_closed = true;
                    }
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    push_char(&mut field, row.len(), '\n');
                }
                other => push_char(&mut field, row.len(), other),
            }
            continue;
        }
        if ch == delimiter {
            row_open = true;
            if row.len() < MAX_CSV_COLUMNS {
                row.push(std::mem::take(&mut field));
            } else {
                field.clear();
            }
            at_field_start = true;
            quote_closed = false;
            continue;
        }
        if ch == '\n' || ch == '\r' {
            if ch == '\r' && chars.peek() == Some(&'\n') {
                chars.next();
            }
            if row_open {
                if row.len() < MAX_CSV_COLUMNS {
                    row.push(std::mem::take(&mut field));
                } else {
                    field.clear();
                }
                rows.push(std::mem::take(&mut row));
                if rows.len() >= MAX_CSV_ROWS {
                    return rows;
                }
            }
            row_open = false;
            field.clear();
            at_field_start = true;
            quote_closed = false;
            continue;
        }
        if ch == '"' && at_field_start && !quote_closed {
            in_quotes = true;
            row_open = true;
            at_field_start = false;
            continue;
        }
        row_open = true;
        at_field_start = false;
        push_char(&mut field, row.len(), ch);
    }

    if (row_open || in_quotes) && rows.len() < MAX_CSV_ROWS {
        if row.len() < MAX_CSV_COLUMNS {
            row.push(field);
        }
        rows.push(row);
    }
    rows
}

fn normalize_rows(mut rows: Vec<Vec<String>>) -> Option<(Vec<String>, Vec<Vec<String>>)> {
    if rows.is_empty() {
        return None;
    }
    let mut columns = rows
        .iter()
        .map(Vec::len)
        .max()
        .unwrap_or(0)
        .min(MAX_CSV_COLUMNS);
    while columns > 0
        && rows
            .iter()
            .all(|row| row.get(columns - 1).is_none_or(String::is_empty))
    {
        columns -= 1;
    }
    if columns == 0 {
        return None;
    }
    for row in &mut rows {
        row.truncate(columns);
        row.resize(columns, String::new());
    }
    let headers = rows.remove(0);
    Some((headers, rows))
}

fn cell_inlines(cell: String) -> Vec<Inline> {
    if cell.is_empty() {
        Vec::new()
    } else {
        vec![Inline::Text(cell)]
    }
}

/// Parses CSV bytes into a read-only table document.
///
/// The input is decoded as UTF-8 (after stripping a UTF-8 BOM); invalid UTF-8
/// falls back to Windows-1254. Delimiters are detected from the first
/// non-empty logical line among comma, semicolon, and tab. The first row is
/// used as headers, rows are padded to the widest row, and trailing entirely
/// empty columns are dropped. Output is capped at [`MAX_CSV_ROWS`] rows and
/// [`MAX_CSV_COLUMNS`] columns. Empty input yields an empty document.
pub fn parse_csv(bytes: &[u8]) -> Result<Document> {
    let text = decode_bytes(bytes);
    if text.trim().is_empty() {
        return Ok(Document::default());
    }
    let delimiter = detect_delimiter(&text);
    let rows = parse_rows(&text, delimiter);
    let Some((headers, data)) = normalize_rows(rows) else {
        return Ok(Document::default());
    };
    let headers = headers.into_iter().map(cell_inlines).collect();
    let rows = data
        .into_iter()
        .map(|row| row.into_iter().map(cell_inlines).collect())
        .collect();
    Ok(Document::new(vec![Block::Table {
        headers,
        rows,
        header_spans: Vec::new(),
        row_spans: Vec::new(),
    }]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delimiter_detection_prefers_highest_count_with_tie_order() {
        assert_eq!(detect_delimiter("a,b;c"), ',');
        assert_eq!(detect_delimiter("a;b;c,d"), ';');
        assert_eq!(detect_delimiter("a\tb;c"), ';');
        assert_eq!(detect_delimiter("a\tb\tc"), '\t');
        assert_eq!(detect_delimiter("single"), ',');
        assert_eq!(detect_delimiter("\n\n\"a\nb\";c;d"), ';');
    }

    #[test]
    fn decoding_strips_utf8_bom_and_falls_back_to_windows_1254() {
        let bom = [0xEF, 0xBB, 0xBF, b'a', b',', b'b'];
        assert_eq!(decode_bytes(&bom), "a,b");
        let cp1254 = [0xF0, b';', 0xFE, b';', 0xFD];
        assert_eq!(decode_bytes(&cp1254), "ğ;ş;ı");
    }
}
