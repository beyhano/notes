use std::io::{Cursor, Write};

use notes_core::{
    Block, Document, Inline, document_to_pptx, parse_csv, parse_markdown, parse_pptx, parse_xlsx,
};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

fn text(value: &str) -> Inline {
    Inline::Text(value.to_string())
}

fn flatten_inlines(inlines: &[Inline], out: &mut String) {
    for inline in inlines {
        match inline {
            Inline::Text(value) | Inline::Code(value) => out.push_str(value),
            Inline::Bold(children)
            | Inline::Italic(children)
            | Inline::Strikethrough(children)
            | Inline::Link { text: children, .. } => flatten_inlines(children, out),
            Inline::Image { alt, .. } => out.push_str(alt),
            Inline::LineBreak => out.push('\n'),
        }
    }
}

fn plain(inlines: &[Inline]) -> String {
    let mut out = String::new();
    flatten_inlines(inlines, &mut out);
    out
}

fn collect_texts(blocks: &[Block], out: &mut Vec<String>) {
    for block in blocks {
        match block {
            Block::Heading { inlines, .. } | Block::Paragraph(inlines) => {
                out.push(plain(inlines));
            }
            Block::List { items, .. } => {
                for item in items {
                    collect_texts(item, out);
                }
            }
            Block::BlockQuote(children) => collect_texts(children, out),
            Block::Table { headers, rows, .. } => {
                for cell in headers {
                    out.push(plain(cell));
                }
                for row in rows {
                    for cell in row {
                        out.push(plain(cell));
                    }
                }
            }
            Block::Image { alt, .. } => out.push(alt.clone()),
            Block::CodeBlock { code, .. } => out.push(code.clone()),
            Block::ThematicBreak => {}
        }
    }
}

fn inline_has<F: Fn(&Inline) -> bool>(inlines: &[Inline], predicate: &F) -> bool {
    inlines.iter().any(|inline| {
        if predicate(inline) {
            return true;
        }
        match inline {
            Inline::Bold(children)
            | Inline::Italic(children)
            | Inline::Strikethrough(children)
            | Inline::Link { text: children, .. } => inline_has(children, predicate),
            _ => false,
        }
    })
}

fn make_zip(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let options = SimpleFileOptions::default();
        for (name, content) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(content.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
    }
    cursor.into_inner()
}

fn slide_titles(bytes: &[u8]) -> Vec<String> {
    let pres = craft_pptx::import(bytes, &craft_pptx::Plain).expect("craft-pptx reads export");
    pres.slides.iter().map(|slide| slide.title()).collect()
}

#[test]
fn markdown_exports_to_valid_pptx_with_turkish_text_and_formatting() {
    let markdown = r#"# Merhaba Şğİıöç

Bu bir **kalın** ve *italik* ve ~~silik~~ ve `kod` metin. Ayrıca [bağlantı](https://example.com) var.

- Birinci madde
- İkinci madde

3. Üçüncü
4. Dördüncü

> Alıntı satırı

| Başlık A | Başlık B |
| --- | --- |
| Hücre 1 | Şğİıöç |

```rust
fn main() { println!("merhaba"); }
```

---

![Resim açıklaması](resim.png)
"#;
    let document = parse_markdown(markdown).expect("parse markdown");
    let bytes = document_to_pptx(&document, Some("Test Belgesi"), None).expect("export pptx");
    assert!(
        bytes.starts_with(b"PK\x03\x04"),
        "PPTX must be a zip package"
    );
    assert!(
        bytes.len() < 250_000,
        "small document should produce a small PPTX, got {} bytes",
        bytes.len()
    );

    let presentation =
        craft_pptx::import(&bytes, &craft_pptx::Plain).expect("craft-pptx reads exported package");
    assert_eq!(presentation.props.title, "Test Belgesi");
    assert_eq!(presentation.slides.len(), 1);
    assert_eq!(presentation.slides[0].title(), "Merhaba Şğİıöç");

    let parsed = parse_pptx(&bytes).expect("parse exported pptx");
    let heading = parsed.blocks.iter().find_map(|block| match block {
        Block::Heading { level, inlines } if *level == 2 => Some(plain(inlines)),
        _ => None,
    });
    assert_eq!(heading.as_deref(), Some("Merhaba Şğİıöç"));

    let paragraph = parsed
        .blocks
        .iter()
        .find_map(|block| match block {
            Block::Paragraph(inlines) if plain(inlines).contains("kalın") => Some(inlines),
            _ => None,
        })
        .expect("formatted paragraph survives");
    let paragraph_text = plain(paragraph);
    for expected in ["kalın", "italik", "silik", "kod", "metin", "bağlantı"] {
        assert!(
            paragraph_text.contains(expected),
            "missing {expected:?} in {paragraph_text:?}"
        );
    }
    assert!(inline_has(paragraph, &|inline| matches!(
        inline,
        Inline::Bold(children) if plain(children).contains("kalın")
    )));
    assert!(inline_has(paragraph, &|inline| matches!(
        inline,
        Inline::Italic(children) if plain(children).contains("italik")
    )));
    assert!(inline_has(paragraph, &|inline| matches!(
        inline,
        Inline::Strikethrough(children) if plain(children).contains("silik")
    )));
    assert!(inline_has(paragraph, &|inline| matches!(
        inline,
        Inline::Link { text, url }
            if plain(text).contains("bağlantı") && url == "https://example.com"
    )));

    let table = parsed
        .blocks
        .iter()
        .find_map(|block| match block {
            Block::Table { headers, rows, .. } => Some((headers, rows)),
            _ => None,
        })
        .expect("table survives");
    assert_eq!(plain(&table.0[0]), "Başlık A");
    assert_eq!(plain(&table.0[1]), "Başlık B");
    assert!(
        inline_has(&table.0[0], &|inline| matches!(
            inline,
            Inline::Bold(children) if plain(children).contains("Başlık A")
        )),
        "header row should be bold"
    );
    assert_eq!(plain(&table.1[0][0]), "Hücre 1");
    assert_eq!(plain(&table.1[0][1]), "Şğİıöç");

    let mut all_texts = Vec::new();
    collect_texts(&parsed.blocks, &mut all_texts);
    for expected in [
        "• Birinci madde",
        "• İkinci madde",
        "3. Üçüncü",
        "4. Dördüncü",
        "Alıntı satırı",
        "fn main() { println!(\"merhaba\"); }",
        "[Image: Resim açıklaması]",
        "────────",
    ] {
        assert!(
            all_texts.iter().any(|value| value.contains(expected)),
            "missing {expected:?} in {all_texts:?}"
        );
    }
}

#[test]
fn long_document_and_headings_split_across_slides_without_losing_text() {
    let mut markdown = String::from("# Start Şğ\n\n");
    for index in 0..40 {
        markdown.push_str(&format!(
            "Paragraph number {index} with repeated content that wraps across a slide.\n\n"
        ));
    }
    markdown.push_str("## Second Heading Şğ\n\n");
    markdown.push_str("Middle marker paragraph.\n\n");
    markdown.push_str("Final Marker Şğİıöç\n");
    let document = parse_markdown(&markdown).expect("parse markdown");
    let bytes = document_to_pptx(&document, None, None).expect("export long pptx");

    let presentation =
        craft_pptx::import(&bytes, &craft_pptx::Plain).expect("craft-pptx reads export");
    assert!(
        presentation.slides.len() > 2,
        "expected multiple slides, got {}",
        presentation.slides.len()
    );
    let titles = slide_titles(&bytes);
    assert!(titles.iter().any(|title| title == "Start Şğ"), "{titles:?}");
    assert!(
        titles.iter().any(|title| title == "Second Heading Şğ"),
        "{titles:?}"
    );

    let parsed = parse_pptx(&bytes).expect("parse exported long pptx");
    let slide_headings = parsed
        .blocks
        .iter()
        .filter(|block| matches!(block, Block::Heading { level: 2, .. }))
        .count();
    assert_eq!(slide_headings, presentation.slides.len());
    let mut all_texts = Vec::new();
    collect_texts(&parsed.blocks, &mut all_texts);
    for expected in [
        "Start Şğ",
        "Paragraph number 0",
        "Paragraph number 39",
        "Final Marker Şğİıöç",
    ] {
        assert!(
            all_texts.iter().any(|value| value.contains(expected)),
            "missing {expected:?} in {all_texts:?}"
        );
    }
}

#[test]
fn empty_document_exports_to_valid_single_slide_pptx() {
    let bytes = document_to_pptx(&Document::default(), None, None).expect("export empty pptx");
    assert!(bytes.starts_with(b"PK\x03\x04"));
    assert!(
        bytes.len() < 100_000,
        "empty PPTX should be tiny, got {} bytes",
        bytes.len()
    );
    let presentation =
        craft_pptx::import(&bytes, &craft_pptx::Plain).expect("craft-pptx reads export");
    assert_eq!(presentation.slides.len(), 1);
    let parsed = parse_pptx(&bytes).expect("parse exported empty pptx");
    assert_eq!(
        parsed.blocks,
        vec![Block::Heading {
            level: 2,
            inlines: vec![text("Slide 1")],
        }]
    );
}

#[test]
fn csv_and_xlsx_documents_export_and_parse_back() {
    let csv = parse_csv(b"Name,Value\nAlice,42\nBob,7\n").expect("parse csv");
    let bytes = document_to_pptx(&csv, Some("data.csv"), None).expect("export csv pptx");
    assert!(bytes.starts_with(b"PK\x03\x04"));
    let parsed = parse_pptx(&bytes).expect("parse csv pptx");
    let table = parsed
        .blocks
        .iter()
        .find_map(|block| match block {
            Block::Table { headers, rows, .. } => Some((headers, rows)),
            _ => None,
        })
        .expect("csv table survives");
    let mut cells = Vec::new();
    for cell in table.0.iter() {
        cells.push(plain(cell));
    }
    for row in table.1.iter() {
        for cell in row {
            cells.push(plain(cell));
        }
    }
    for expected in ["Name", "Value", "Alice", "42", "Bob", "7"] {
        assert!(
            cells.iter().any(|cell| cell == expected),
            "missing {expected:?} in {cells:?}"
        );
    }

    let workbook = r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="sharedStrings" Target="sharedStrings.xml"/>
</Relationships>"#;
    let shared = r#"<?xml version="1.0" encoding="UTF-8"?>
<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <si><t>Product</t></si>
  <si><t>Price</t></si>
  <si><t>Kalem</t></si>
</sst>"#;
    let sheet = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="s"><v>0</v></c>
      <c r="B1" t="s"><v>1</v></c>
    </row>
    <row r="2">
      <c r="A2" t="s"><v>2</v></c>
      <c r="B2"><v>42</v></c>
    </row>
  </sheetData>
</worksheet>"#;
    let xlsx = parse_xlsx(&make_zip(&[
        ("xl/workbook.xml", workbook),
        ("xl/_rels/workbook.xml.rels", rels),
        ("xl/sharedStrings.xml", shared),
        ("xl/worksheets/sheet1.xml", sheet),
    ]))
    .expect("parse xlsx");
    let bytes = document_to_pptx(&xlsx, Some("book.xlsx"), None).expect("export xlsx pptx");
    assert!(bytes.starts_with(b"PK\x03\x04"));
    let parsed = parse_pptx(&bytes).expect("parse xlsx pptx");
    let heading = parsed.blocks.iter().find_map(|block| match block {
        Block::Heading { level, inlines } if *level == 2 => Some(plain(inlines)),
        _ => None,
    });
    assert_eq!(heading.as_deref(), Some("Sheet1"));
    let mut all_texts = Vec::new();
    collect_texts(&parsed.blocks, &mut all_texts);
    for expected in ["Product", "Price", "Kalem", "42"] {
        assert!(
            all_texts.iter().any(|value| value == expected),
            "missing {expected:?} in {all_texts:?}"
        );
    }
}

#[test]
fn images_become_placeholders_without_external_files() {
    let document = Document::new(vec![
        Block::Image {
            alt: "PNG alt".to_string(),
            src: "pic.png".to_string(),
        },
        Block::Paragraph(vec![
            text("before "),
            Inline::Image {
                alt: "inline alt".to_string(),
                src: "https://example.com/x.png".to_string(),
            },
            text(" after"),
        ]),
    ]);
    let bytes = document_to_pptx(&document, None, None).expect("export image pptx");
    assert!(bytes.starts_with(b"PK\x03\x04"));
    let parsed = parse_pptx(&bytes).expect("parse image pptx");
    let mut all_texts = Vec::new();
    collect_texts(&parsed.blocks, &mut all_texts);
    for expected in ["[Image: PNG alt]", "[Image: inline alt]", "before", "after"] {
        assert!(
            all_texts.iter().any(|value| value.contains(expected)),
            "missing {expected:?} in {all_texts:?}"
        );
    }
}

#[test]
fn tall_tables_split_across_slides() {
    let mut markdown = String::from("| Name | Value |\n| --- | --- |\n");
    for index in 0..40 {
        markdown.push_str(&format!("| Row {index} | Value {index} |\n"));
    }
    let document = parse_markdown(&markdown).expect("parse markdown");
    let bytes = document_to_pptx(&document, None, None).expect("export table pptx");
    let presentation =
        craft_pptx::import(&bytes, &craft_pptx::Plain).expect("craft-pptx reads export");
    assert!(
        presentation.slides.len() > 1,
        "tall table should split across slides, got {}",
        presentation.slides.len()
    );
    let parsed = parse_pptx(&bytes).expect("parse table pptx");
    let mut all_texts = Vec::new();
    collect_texts(&parsed.blocks, &mut all_texts);
    for expected in ["Name", "Row 0", "Row 39", "Value 39"] {
        assert!(
            all_texts.iter().any(|value| value == expected),
            "missing {expected:?} in {all_texts:?}"
        );
    }
}

#[test]
fn pathological_documents_are_capped_without_panicking() {
    let mut block = Block::Paragraph(vec![text("deep leaf")]);
    for _ in 0..40 {
        block = Block::BlockQuote(vec![block]);
    }
    let headers: Vec<Vec<Inline>> = (0..40)
        .map(|index| vec![text(&format!("H{index}"))])
        .collect();
    let row: Vec<Vec<Inline>> = (0..40)
        .map(|index| vec![text(&format!("C{index}"))])
        .collect();
    let long_text = "A".repeat(30_000);
    let mut code = String::new();
    for index in 0..5_100 {
        code.push_str(&format!("line {index}\n"));
    }
    let document = Document::new(vec![
        block,
        Block::Table {
            headers,
            rows: vec![row],
            header_spans: Vec::new(),
            row_spans: Vec::new(),
        },
        Block::Paragraph(vec![text(&long_text)]),
        Block::CodeBlock {
            lang: Some("txt".to_string()),
            code,
        },
    ]);
    let bytes = document_to_pptx(&document, Some("caps"), None).expect("export capped pptx");
    assert!(bytes.starts_with(b"PK\x03\x04"));
    assert!(
        bytes.len() < 3_000_000,
        "capped PPTX should stay bounded, got {} bytes",
        bytes.len()
    );
    let presentation =
        craft_pptx::import(&bytes, &craft_pptx::Plain).expect("craft-pptx reads export");
    assert!(presentation.slides.len() <= 500);
    assert!(parse_pptx(&bytes).is_ok());
}
