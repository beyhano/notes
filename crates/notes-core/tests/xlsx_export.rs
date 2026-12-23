use std::io::{Cursor, Read};

use notes_core::{Block, Document, Inline, document_to_xlsx, parse_markdown, parse_xlsx};
use zip::ZipArchive;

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

fn read_zip_entry(bytes: &[u8], name: &str) -> Option<String> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).expect("valid zip");
    let mut file = archive.by_name(name).ok()?;
    let mut content = String::new();
    file.read_to_string(&mut content).expect("read entry");
    Some(content)
}

fn zip_names(bytes: &[u8]) -> Vec<String> {
    let archive = ZipArchive::new(Cursor::new(bytes)).expect("valid zip");
    archive
        .file_names()
        .filter_map(|name| name.ok().map(|name| name.into_owned()))
        .collect()
}

fn plain(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for inline in inlines {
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

fn sheet_tables(document: &Document) -> Vec<(String, Vec<String>, Vec<Vec<String>>)> {
    let mut sheets = Vec::new();
    let mut current: Option<(String, Vec<String>, Vec<Vec<String>>)> = None;
    for block in &document.blocks {
        match block {
            Block::Heading { level, inlines } if *level == 2 => {
                if let Some(sheet) = current.take() {
                    sheets.push(sheet);
                }
                current = Some((plain(inlines), Vec::new(), Vec::new()));
            }
            Block::Table { headers, rows, .. } => {
                let sheet = current.as_mut().expect("table after sheet heading");
                sheet.1 = headers.iter().map(|cell| plain(cell)).collect();
                sheet.2 = rows
                    .iter()
                    .map(|row| row.iter().map(|cell| plain(cell)).collect())
                    .collect();
            }
            _ => {}
        }
    }
    if let Some(sheet) = current {
        sheets.push(sheet);
    }
    sheets
}

#[test]
fn markdown_exports_to_valid_xlsx_with_inline_strings_and_bold_header() {
    let markdown = r#"# Rapor Şğİıöç

Giriş paragrafı.

| Başlık A | Başlık B |
| --- | --- |
| Hücre 1 | Şğİıöç |
"#;
    let document = parse_markdown(markdown).expect("parse markdown");
    let bytes = document_to_xlsx(&document, Some("Test Belgesi")).expect("export xlsx");
    assert!(bytes.starts_with(b"PK\x03\x04"), "XLSX must be a zip");
    assert!(bytes.len() < 200_000, "small workbook, got {}", bytes.len());

    let names = zip_names(&bytes);
    assert!(names.iter().any(|name| name == "[Content_Types].xml"));
    assert!(names.iter().any(|name| name == "xl/workbook.xml"));
    assert!(names.iter().any(|name| name == "xl/styles.xml"));
    assert!(names.iter().any(|name| name == "xl/worksheets/sheet1.xml"));
    assert!(!names.iter().any(|name| name.contains("sharedStrings")));

    let sheet_xml = read_zip_entry(&bytes, "xl/worksheets/sheet1.xml").expect("sheet xml");
    assert!(sheet_xml.contains("t=\"inlineStr\""));
    assert!(sheet_xml.contains("xml:space=\"preserve\""));
    assert!(sheet_xml.contains("s=\"1\""), "header cells use bold style");
    assert!(sheet_xml.contains("r=\"A1\""));

    let parsed = parse_xlsx(&bytes).expect("our parser reads exported XLSX");
    let sheets = sheet_tables(&parsed);
    assert_eq!(sheets.len(), 1);
    assert_eq!(sheets[0].0, "Rapor Şğİıöç");
    assert_eq!(sheets[0].1, vec!["Başlık A", "Başlık B"]);
    assert_eq!(sheets[0].2, vec![vec!["Hücre 1", "Şğİıöç"]]);
}

#[test]
fn multiple_tables_use_sanitized_unique_sheet_names_in_order() {
    let long_heading = "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let document = Document::new(vec![
        Block::Heading {
            level: 1,
            inlines: vec![text("Data: 2024/A")],
        },
        Block::Table {
            headers: cells(&["first"]),
            rows: vec![cells(&["1"])],
            header_spans: Vec::new(),
            row_spans: Vec::new(),
        },
        Block::Heading {
            level: 2,
            inlines: vec![text("Data: 2024/A")],
        },
        Block::Table {
            headers: cells(&["second"]),
            rows: vec![cells(&["2"])],
            header_spans: Vec::new(),
            row_spans: Vec::new(),
        },
        Block::Heading {
            level: 2,
            inlines: vec![text(long_heading)],
        },
        Block::Table {
            headers: cells(&["third"]),
            rows: vec![cells(&["3"])],
            header_spans: Vec::new(),
            row_spans: Vec::new(),
        },
        Block::Heading {
            level: 2,
            inlines: vec![text("???")],
        },
        Block::Table {
            headers: cells(&["fourth"]),
            rows: vec![cells(&["4"])],
            header_spans: Vec::new(),
            row_spans: Vec::new(),
        },
    ]);
    let bytes = document_to_xlsx(&document, None).expect("export xlsx");
    let parsed = parse_xlsx(&bytes).expect("parse exported xlsx");
    let sheets = sheet_tables(&parsed);
    let names: Vec<&str> = sheets.iter().map(|sheet| sheet.0.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "Data  2024 A",
            "Data  2024 A 2",
            "ABCDEFGHIJKLMNOPQRSTUVWXYZ01234",
            "Sheet4",
        ]
    );
    assert_eq!(sheets[0].1, vec!["first"]);
    assert_eq!(sheets[1].1, vec!["second"]);
    assert_eq!(sheets[2].1, vec!["third"]);
    assert_eq!(sheets[3].1, vec!["fourth"]);

    let no_heading = table_doc(&["x"], &[&["1"]]);
    let parsed =
        parse_xlsx(&document_to_xlsx(&no_heading, None).expect("export")).expect("parse xlsx");
    let sheets = sheet_tables(&parsed);
    assert_eq!(sheets.len(), 1);
    assert_eq!(sheets[0].0, "Sheet1");
}

#[test]
fn no_table_document_export_single_column_rows_from_text_blocks() {
    let document = Document::new(vec![
        Block::Heading {
            level: 1,
            inlines: vec![text("Title")],
        },
        Block::Paragraph(vec![text("Hello "), Inline::Bold(vec![text("bold")])]),
        Block::CodeBlock {
            lang: Some("rust".to_string()),
            code: "line one\nline two\n".to_string(),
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
    let bytes = document_to_xlsx(&document, None).expect("export xlsx");
    let parsed = parse_xlsx(&bytes).expect("parse xlsx");
    let sheets = sheet_tables(&parsed);
    assert_eq!(sheets.len(), 1);
    assert_eq!(sheets[0].0, "Sheet1");
    assert_eq!(sheets[0].1, vec!["Title"]);
    let rows: Vec<Vec<String>> = sheets[0]
        .2
        .iter()
        .map(|row| vec![row.first().cloned().unwrap_or_default()])
        .collect();
    assert_eq!(
        rows,
        vec![
            vec!["Hello bold".to_string()],
            vec!["line one".to_string()],
            vec!["line two".to_string()],
            vec!["item a".to_string()],
            vec!["nested b".to_string()],
            vec!["quote".to_string()],
        ]
    );
}

#[test]
fn empty_document_exports_an_empty_sheet() {
    let bytes = document_to_xlsx(&Document::default(), None).expect("export empty xlsx");
    assert!(bytes.starts_with(b"PK\x03\x04"));
    let parsed = parse_xlsx(&bytes).expect("parse empty workbook");
    assert_eq!(
        parsed.blocks,
        vec![Block::Heading {
            level: 2,
            inlines: vec![text("Sheet1")],
        }]
    );
    let sheet_xml = read_zip_entry(&bytes, "xl/worksheets/sheet1.xml").expect("sheet xml");
    assert!(sheet_xml.contains("<sheetData></sheetData>"));
}

#[test]
fn xml_special_characters_controls_and_whitespace_round_trip() {
    let document = Document::new(vec![Block::Table {
        headers: cells(&["A & B", "x < y > z", "\"quoted\" 'apos'"]),
        rows: vec![
            cells(&["  spaces  ", "a\u{0007}b", "line1\nline2"]),
            cells(&["", "tail", "amp &amp; literal"]),
        ],
        header_spans: Vec::new(),
        row_spans: Vec::new(),
    }]);
    let bytes = document_to_xlsx(&document, None).expect("export xlsx");
    let sheet_xml = read_zip_entry(&bytes, "xl/worksheets/sheet1.xml").expect("sheet xml");
    assert!(sheet_xml.contains("A &amp; B"));
    assert!(sheet_xml.contains("x &lt; y &gt; z"));
    assert!(sheet_xml.contains("&quot;quoted&quot; &apos;apos&apos;"));
    assert!(!sheet_xml.contains('\u{0007}'));

    let parsed = parse_xlsx(&bytes).expect("parse xlsx");
    let sheets = sheet_tables(&parsed);
    assert_eq!(sheets.len(), 1);
    assert_eq!(sheets[0].1, vec!["A & B", "x < y > z", "\"quoted\" 'apos'"]);
    assert_eq!(
        sheets[0].2,
        vec![
            vec!["  spaces  ", "ab", "line1\nline2"],
            vec!["", "tail", "amp &amp; literal"],
        ]
    );
}

#[test]
fn caps_limit_sheets_rows_columns_and_cell_length() {
    let many_tables = Document::new(
        (0..25)
            .flat_map(|index| {
                [
                    Block::Heading {
                        level: 2,
                        inlines: vec![text(&format!("Sheet H{index}"))],
                    },
                    Block::Table {
                        headers: cells(&["h"]),
                        rows: vec![cells(&["v"])],
                        header_spans: Vec::new(),
                        row_spans: Vec::new(),
                    },
                ]
            })
            .collect(),
    );
    let bytes = document_to_xlsx(&many_tables, None).expect("export many sheets");
    let parsed = parse_xlsx(&bytes).expect("parse");
    let sheets = sheet_tables(&parsed);
    assert_eq!(sheets.len(), 20);
    assert_eq!(sheets[0].0, "Sheet H0");
    assert_eq!(sheets[19].0, "Sheet H19");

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
    let bytes = document_to_xlsx(&tall, None).expect("export tall");
    let sheet_xml = read_zip_entry(&bytes, "xl/worksheets/sheet1.xml").expect("sheet xml");
    assert_eq!(sheet_xml.matches("<row ").count(), 2000);

    let wide_headers: Vec<String> = (0..120).map(|index| format!("c{index}")).collect();
    let wide_refs: Vec<&str> = wide_headers.iter().map(String::as_str).collect();
    let wide = table_doc(&wide_refs, &[&wide_refs]);
    let bytes = document_to_xlsx(&wide, None).expect("export wide");
    let sheet_xml = read_zip_entry(&bytes, "xl/worksheets/sheet1.xml").expect("sheet xml");
    assert!(sheet_xml.contains("r=\"CV1\""));
    assert!(!sheet_xml.contains("r=\"CW1\""));

    let long_value = "x".repeat(33_000);
    let long = table_doc(&[&long_value], &[&[&long_value]]);
    let bytes = document_to_xlsx(&long, None).expect("export long");
    let parsed = parse_xlsx(&bytes).expect("parse long");
    let sheets = sheet_tables(&parsed);
    assert_eq!(sheets[0].1[0].chars().count(), 32_767);
    assert_eq!(sheets[0].2[0][0].chars().count(), 32_767);
}
