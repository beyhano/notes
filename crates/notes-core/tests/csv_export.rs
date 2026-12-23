use notes_core::{Block, Document, Inline, document_to_csv, parse_csv};

fn text(value: &str) -> Inline {
    Inline::Text(value.to_string())
}

fn cells(values: &[&str]) -> Vec<Vec<Inline>> {
    values.iter().map(|value| vec![text(value)]).collect()
}

fn table_doc(headers: &[&str], rows: &[&[&str]]) -> Document {
    Document::new(vec![Block::Table {
        headers: cells(headers),
        rows: rows
            .iter()
            .map(|row| cells(row))
            .collect::<Vec<Vec<Vec<Inline>>>>(),
        header_spans: Vec::new(),
        row_spans: Vec::new(),
    }])
}

fn plain(cell: &[Inline]) -> String {
    let mut out = String::new();
    for inline in cell {
        match inline {
            Inline::Text(value) | Inline::Code(value) => out.push_str(value),
            Inline::Bold(children)
            | Inline::Italic(children)
            | Inline::Strikethrough(children)
            | Inline::Link { text: children, .. } => out.push_str(&plain(children)),
            Inline::Image { alt, .. } => out.push_str(alt),
            Inline::LineBreak => out.push(' '),
        }
    }
    out
}

fn parse_table(bytes: &[u8]) -> (Vec<String>, Vec<Vec<String>>) {
    let document = parse_csv(bytes).expect("parse csv");
    assert_eq!(document.blocks.len(), 1, "expected one table");
    match &document.blocks[0] {
        Block::Table { headers, rows, .. } => (
            headers.iter().map(|cell| plain(cell)).collect(),
            rows.iter()
                .map(|row| row.iter().map(|cell| plain(cell)).collect())
                .collect(),
        ),
        other => panic!("expected table, got {other:?}"),
    }
}

fn decode_without_bom(bytes: &[u8]) -> &str {
    let stripped = bytes
        .strip_prefix(&[0xEF, 0xBB, 0xBF])
        .expect("CSV export starts with UTF-8 BOM");
    std::str::from_utf8(stripped).expect("valid UTF-8")
}

#[test]
fn csv_round_trips_quoted_fields_bom_crlf_and_turkish_characters() {
    let document = table_doc(
        &["Ad, Soyad", "Not \"x\"", "Şğİıöç"],
        &[
            &["Doe, John", "satır bir\nsatır iki", "değer"],
            &["Say \"hi\"", "düz", "a\rb"],
        ],
    );
    let bytes = document_to_csv(&document).expect("export csv");
    assert!(bytes.starts_with(&[0xEF, 0xBB, 0xBF]));
    let text = decode_without_bom(&bytes);
    assert!(text.ends_with("\r\n"));
    assert!(text.contains("\"Ad, Soyad\""));
    assert!(text.contains("\"Not \"\"x\"\"\""));
    assert!(text.contains("\"satır bir\nsatır iki\""));
    assert!(text.contains("\"Say \"\"hi\"\"\""));
    assert!(text.contains("\"a\rb\""));

    let (headers, rows) = parse_table(&bytes);
    assert_eq!(headers, vec!["Ad, Soyad", "Not \"x\"", "Şğİıöç"]);
    assert_eq!(
        rows,
        vec![
            vec!["Doe, John", "satır bir\nsatır iki", "değer"],
            vec!["Say \"hi\"", "düz", "a\nb"],
        ]
    );
}

#[test]
fn simple_records_use_crlf_and_plain_fields_are_not_quoted() {
    let document = table_doc(&["a", "b"], &[&["1", "plain"]]);
    let bytes = document_to_csv(&document).expect("export csv");
    assert_eq!(decode_without_bom(&bytes), "a,b\r\n1,plain\r\n");
}

#[test]
fn multiple_tables_are_separated_by_one_empty_line() {
    let document = Document::new(vec![
        Block::Heading {
            level: 2,
            inlines: vec![text("First")],
        },
        Block::Table {
            headers: cells(&["h1", "h2"]),
            rows: vec![cells(&["a", "b"])],
            header_spans: Vec::new(),
            row_spans: Vec::new(),
        },
        Block::Paragraph(vec![text("between tables")]),
        Block::Table {
            headers: cells(&["x"]),
            rows: vec![cells(&["y"])],
            header_spans: Vec::new(),
            row_spans: Vec::new(),
        },
    ]);
    let bytes = document_to_csv(&document).expect("export csv");
    let text = decode_without_bom(&bytes);
    assert_eq!(text, "h1,h2\r\na,b\r\n\r\nx\r\ny\r\n");
    let mut sections = text.trim_end_matches("\r\n").split("\r\n\r\n");
    let first = sections.next().expect("first section");
    let second = sections.next().expect("second section");
    assert!(sections.next().is_none());
    assert_eq!(
        parse_table(first.as_bytes()),
        (
            vec!["h1".to_string(), "h2".to_string()],
            vec![vec!["a".to_string(), "b".to_string()]],
        )
    );
    assert_eq!(
        parse_table(second.as_bytes()),
        (vec!["x".to_string()], vec![vec!["y".to_string()]])
    );
}

#[test]
fn no_table_document_writes_text_blocks_as_single_column_rows() {
    let document = Document::new(vec![
        Block::Heading {
            level: 1,
            inlines: vec![text("Title")],
        },
        Block::Paragraph(vec![text("Hello, "), text("world")]),
        Block::CodeBlock {
            lang: None,
            code: "code one\ncode, two\n".to_string(),
        },
        Block::List {
            ordered: false,
            start: None,
            items: vec![
                vec![Block::Paragraph(vec![text("item a")])],
                vec![Block::List {
                    ordered: false,
                    start: None,
                    items: vec![vec![Block::Paragraph(vec![text("nested b")])]],
                }],
            ],
        },
        Block::BlockQuote(vec![Block::Paragraph(vec![text("quote")])]),
        Block::Image {
            alt: "ignored".to_string(),
            src: "pic.png".to_string(),
        },
        Block::ThematicBreak,
    ]);
    let bytes = document_to_csv(&document).expect("export csv");
    let text = decode_without_bom(&bytes);
    assert_eq!(
        text,
        "Title\r\n\"Hello, world\"\r\ncode one\r\n\"code, two\"\r\nitem a\r\nnested b\r\nquote\r\n"
    );
    let (headers, rows) = parse_table(&bytes);
    assert_eq!(headers, vec!["Title"]);
    assert_eq!(
        rows,
        vec![
            vec!["Hello, world"],
            vec!["code one"],
            vec!["code, two"],
            vec!["item a"],
            vec!["nested b"],
            vec!["quote"],
        ]
    );
}

#[test]
fn empty_document_produces_empty_csv_output() {
    let bytes = document_to_csv(&Document::default()).expect("export empty csv");
    assert!(bytes.is_empty());
    assert!(parse_csv(&bytes).expect("parse empty").blocks.is_empty());
}

#[test]
fn csv_caps_rows_columns_and_cell_length() {
    let mut rows = Vec::new();
    for index in 0..2100 {
        rows.push(cells(&[&format!("r{index}")]));
    }
    let tall = Document::new(vec![Block::Table {
        headers: cells(&["header"]),
        rows,
        header_spans: Vec::new(),
        row_spans: Vec::new(),
    }]);
    let bytes = document_to_csv(&tall).expect("export tall csv");
    let text = decode_without_bom(&bytes);
    assert_eq!(text.matches("\r\n").count(), 2000);
    let (headers, rows) = parse_table(&bytes);
    assert_eq!(headers, vec!["header"]);
    assert_eq!(rows.len(), 1999);
    assert_eq!(rows[0], vec!["r0"]);
    assert_eq!(rows[1998], vec!["r1998"]);

    let wide_headers: Vec<String> = (0..120).map(|index| format!("c{index}")).collect();
    let wide_refs: Vec<&str> = wide_headers.iter().map(String::as_str).collect();
    let wide = table_doc(&wide_refs, &[&wide_refs]);
    let bytes = document_to_csv(&wide).expect("export wide csv");
    let text = decode_without_bom(&bytes);
    let first_line = text.split("\r\n").next().expect("first line");
    let fields: Vec<&str> = first_line.split(',').collect();
    assert_eq!(fields.len(), 100);
    assert_eq!(fields[0], "c0");
    assert_eq!(fields[99], "c99");
    assert_eq!(fields.iter().filter(|field| **field == "c119").count(), 0);

    let long_value = "x".repeat(33_000);
    let long = table_doc(&[&long_value], &[&[&long_value]]);
    let bytes = document_to_csv(&long).expect("export long csv");
    let (headers, rows) = parse_table(&bytes);
    assert_eq!(headers[0].len(), 32_767);
    assert_eq!(rows[0][0].len(), 32_767);
}
