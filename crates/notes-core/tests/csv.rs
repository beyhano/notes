use notes_core::{Block, Document, Inline, MAX_CSV_COLUMNS, MAX_CSV_ROWS, parse_csv};

fn table(document: &Document) -> (&Vec<Vec<Inline>>, &Vec<Vec<Vec<Inline>>>) {
    assert_eq!(document.blocks.len(), 1, "expected one table block");
    match &document.blocks[0] {
        Block::Table { headers, rows, .. } => (headers, rows),
        other => panic!("expected table, got {other:?}"),
    }
}

fn plain(cell: &[Inline]) -> String {
    match cell {
        [] => String::new(),
        [Inline::Text(value)] => value.clone(),
        other => panic!("unexpected cell inlines: {other:?}"),
    }
}

fn row_strings(row: &[Vec<Inline>]) -> Vec<String> {
    row.iter().map(|cell| plain(cell)).collect()
}

#[test]
fn quoted_fields_with_commas_newlines_and_escaped_quotes() {
    let csv = "name,note\n\"Doe, John\",\"line one\nline two\"\n\"Say \"\"hi\"\"\",plain\n";
    let document = parse_csv(csv.as_bytes()).unwrap();
    let (headers, rows) = table(&document);
    assert_eq!(row_strings(headers), vec!["name", "note"]);
    assert_eq!(rows.len(), 2);
    assert_eq!(
        row_strings(&rows[0]),
        vec!["Doe, John", "line one\nline two"]
    );
    assert_eq!(row_strings(&rows[1]), vec!["Say \"hi\"", "plain"]);
}

#[test]
fn detects_semicolon_and_tab_delimiters() {
    let semicolon = "a;b;c\n1;2;3\n";
    let document = parse_csv(semicolon.as_bytes()).unwrap();
    let (headers, rows) = table(&document);
    assert_eq!(row_strings(headers), vec!["a", "b", "c"]);
    assert_eq!(row_strings(&rows[0]), vec!["1", "2", "3"]);

    let tab = "a\tb\n1\t2\n";
    let document = parse_csv(tab.as_bytes()).unwrap();
    let (headers, rows) = table(&document);
    assert_eq!(row_strings(headers), vec!["a", "b"]);
    assert_eq!(row_strings(&rows[0]), vec!["1", "2"]);

    // Ties prefer comma, then semicolon, then tab.
    let tie = "a;b,c\n1;2,3\n";
    let document = parse_csv(tie.as_bytes()).unwrap();
    let (headers, _) = table(&document);
    assert_eq!(row_strings(headers), vec!["a;b", "c"]);

    let tie2 = "a\tb;c\n1\t2;3\n";
    let document = parse_csv(tie2.as_bytes()).unwrap();
    let (headers, _) = table(&document);
    assert_eq!(row_strings(headers), vec!["a\tb", "c"]);
}

#[test]
fn handles_crlf_and_cr_line_endings_and_trailing_newlines() {
    let crlf = "a,b\r\n1,2\r\n";
    let document = parse_csv(crlf.as_bytes()).unwrap();
    let (headers, rows) = table(&document);
    assert_eq!(row_strings(headers), vec!["a", "b"]);
    assert_eq!(rows.len(), 1);
    assert_eq!(row_strings(&rows[0]), vec!["1", "2"]);

    let cr = "a,b\r1,2\r";
    let document = parse_csv(cr.as_bytes()).unwrap();
    let (headers, rows) = table(&document);
    assert_eq!(row_strings(headers), vec!["a", "b"]);
    assert_eq!(row_strings(&rows[0]), vec!["1", "2"]);

    let quoted_crlf = "a,b\n\"x\r\ny\",z\n";
    let document = parse_csv(quoted_crlf.as_bytes()).unwrap();
    let (_, rows) = table(&document);
    assert_eq!(row_strings(&rows[0]), vec!["x\ny", "z"]);
}

#[test]
fn strips_utf8_bom() {
    let mut bytes = vec![0xEF, 0xBB, 0xBF];
    bytes.extend_from_slice("başlık,değer\n1,2\n".as_bytes());
    let document = parse_csv(&bytes).unwrap();
    let (headers, rows) = table(&document);
    assert_eq!(row_strings(headers), vec!["başlık", "değer"]);
    assert_eq!(row_strings(&rows[0]), vec!["1", "2"]);
}

#[test]
fn empty_input_and_blank_lines() {
    assert!(parse_csv(b"").unwrap().blocks.is_empty());
    assert!(parse_csv(b"\n\n\r\n").unwrap().blocks.is_empty());
    assert!(parse_csv(b"   \n").unwrap().blocks.is_empty());

    let document = parse_csv(b"a,b\n\n1,2\n\n").unwrap();
    let (headers, rows) = table(&document);
    assert_eq!(row_strings(headers), vec!["a", "b"]);
    assert_eq!(rows.len(), 1);
    assert_eq!(row_strings(&rows[0]), vec!["1", "2"]);
}

#[test]
fn empty_cells_are_preserved_and_ragged_rows_padded() {
    let csv = "a,b,c\n1,,3\n4,5\n,,\n";
    let document = parse_csv(csv.as_bytes()).unwrap();
    let (headers, rows) = table(&document);
    assert_eq!(row_strings(headers), vec!["a", "b", "c"]);
    assert_eq!(rows.len(), 3);
    assert_eq!(row_strings(&rows[0]), vec!["1", "", "3"]);
    assert_eq!(row_strings(&rows[1]), vec!["4", "5", ""]);
    assert_eq!(row_strings(&rows[2]), vec!["", "", ""]);
    assert!(rows[0][1].is_empty());
    assert!(rows[1][2].is_empty());
}

#[test]
fn trailing_empty_columns_are_trimmed() {
    let csv = "a,b,\n1,2,\n3,4,\n";
    let document = parse_csv(csv.as_bytes()).unwrap();
    let (headers, rows) = table(&document);
    assert_eq!(headers.len(), 2);
    assert_eq!(rows[0].len(), 2);
    assert_eq!(row_strings(headers), vec!["a", "b"]);

    let all_empty = ",,\n,,\n";
    assert!(parse_csv(all_empty.as_bytes()).unwrap().blocks.is_empty());
}

#[test]
fn single_row_becomes_headers_without_body_rows() {
    let document = parse_csv(b"only,header\n").unwrap();
    let (headers, rows) = table(&document);
    assert_eq!(row_strings(headers), vec!["only", "header"]);
    assert!(rows.is_empty());
}

#[test]
fn unclosed_quote_consumes_to_end_gracefully() {
    let csv = "a,b\n1,\"unterminated, value\nstill in field";
    let document = parse_csv(csv.as_bytes()).unwrap();
    let (headers, rows) = table(&document);
    assert_eq!(row_strings(headers), vec!["a", "b"]);
    assert_eq!(rows.len(), 1);
    assert_eq!(
        row_strings(&rows[0]),
        vec!["1", "unterminated, value\nstill in field"]
    );
}

#[test]
fn preserves_spaces_inside_quoted_fields_and_trailing_empty_field() {
    let csv = "\"  padded  \",b\n\" x \",y,\n";
    let document = parse_csv(csv.as_bytes()).unwrap();
    let (headers, rows) = table(&document);
    assert_eq!(row_strings(headers), vec!["  padded  ", "b"]);
    assert_eq!(row_strings(&rows[0]), vec![" x ", "y"]);
    // The trailing delimiter on the data row adds an empty third column
    // because the header only has two columns; the row is padded to width 2
    // after the trailing all-empty column is trimmed.
    assert_eq!(rows[0].len(), 2);
}

#[test]
fn invalid_utf8_falls_back_to_windows_1254() {
    let mut bytes = vec![0xF0, b';', 0xFE, b';', 0xFD, b'\n'];
    bytes.extend_from_slice(&[0xC7, b';', 0xDD, b';', 0xDE]);
    let document = parse_csv(&bytes).unwrap();
    let (headers, rows) = table(&document);
    assert_eq!(row_strings(headers), vec!["ğ", "ş", "ı"]);
    assert_eq!(rows.len(), 1);
    assert_eq!(row_strings(&rows[0]), vec!["Ç", "İ", "Ş"]);
}

#[test]
fn row_and_column_caps_are_enforced() {
    let mut csv = String::from("h1,h2\n");
    for index in 0..(MAX_CSV_ROWS + 50) {
        csv.push_str(&format!("{index},v{index}\n"));
    }
    let document = parse_csv(csv.as_bytes()).unwrap();
    let (headers, rows) = table(&document);
    assert_eq!(headers.len(), 2);
    assert_eq!(rows.len(), MAX_CSV_ROWS - 1);
    assert_eq!(row_strings(&rows[rows.len() - 1]), vec!["1998", "v1998"]);

    let mut wide = String::new();
    for column in 0..(MAX_CSV_COLUMNS + 20) {
        if column > 0 {
            wide.push(',');
        }
        wide.push_str(&format!("c{column}"));
    }
    wide.push('\n');
    for column in 0..(MAX_CSV_COLUMNS + 20) {
        if column > 0 {
            wide.push(',');
        }
        wide.push_str(&format!("v{column}"));
    }
    let document = parse_csv(wide.as_bytes()).unwrap();
    let (headers, rows) = table(&document);
    assert_eq!(headers.len(), MAX_CSV_COLUMNS);
    assert_eq!(rows[0].len(), MAX_CSV_COLUMNS);
    assert_eq!(plain(&headers[MAX_CSV_COLUMNS - 1]), "c99");
    assert_eq!(plain(&rows[0][MAX_CSV_COLUMNS - 1]), "v99");
}
