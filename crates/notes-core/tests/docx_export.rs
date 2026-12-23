use std::fs;
use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use notes_core::{
    Block, Document, Inline, document_to_docx, parse_csv, parse_docx, parse_markdown, parse_xlsx,
};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(name: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("notes-docx-{name}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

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

fn body_blocks(document: &Document) -> Vec<&Block> {
    document.blocks.iter().collect()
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

#[test]
fn markdown_exports_to_valid_docx_with_turkish_text_and_formatting() {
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
"#;
    let document = parse_markdown(markdown).expect("parse markdown");
    let bytes = document_to_docx(&document, Some("Test Belgesi"), None).expect("export docx");
    assert!(
        bytes.starts_with(b"PK\x03\x04"),
        "DOCX must be a zip package"
    );
    assert!(
        bytes.len() < 200_000,
        "small document should produce a small DOCX, got {} bytes",
        bytes.len()
    );

    let word = craft_docx::read(&bytes).expect("craft-docx reads exported package");
    assert_eq!(word.core.title, "Test Belgesi");

    let parsed = parse_docx(&bytes).expect("parse exported docx");
    let blocks = body_blocks(&parsed);

    let heading = blocks.iter().find_map(|block| match block {
        Block::Heading { level, inlines } if *level == 1 => Some(plain(inlines)),
        _ => None,
    });
    assert_eq!(heading.as_deref(), Some("Merhaba Şğİıöç"));

    let paragraph = blocks.iter().find_map(|block| match block {
        Block::Paragraph(inlines) if plain(inlines).contains("kalın") => Some(inlines),
        _ => None,
    });
    let paragraph = paragraph.expect("formatted paragraph survives");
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

    let table = blocks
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
    ] {
        assert!(
            all_texts.iter().any(|value| value.contains(expected)),
            "missing {expected:?} in {all_texts:?}"
        );
    }

    let quote = blocks.iter().find_map(|block| match block {
        Block::Paragraph(inlines) if plain(inlines).contains("Alıntı satırı") => Some(inlines),
        _ => None,
    });
    let quote = quote.expect("blockquote paragraph survives");
    assert!(inline_has(quote, &|inline| matches!(
        inline,
        Inline::Italic(children) if plain(children).contains("Alıntı satırı")
    )));
}

#[test]
fn empty_document_exports_to_valid_docx() {
    let bytes = document_to_docx(&Document::default(), None, None).expect("export empty docx");
    assert!(bytes.starts_with(b"PK\x03\x04"));
    assert!(
        bytes.len() < 100_000,
        "empty DOCX should be tiny, got {} bytes",
        bytes.len()
    );
    let parsed = parse_docx(&bytes).expect("parse empty exported docx");
    assert!(parsed.blocks.is_empty());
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

#[test]
fn csv_and_xlsx_documents_export_and_parse_back() {
    let csv = parse_csv(b"Name,Value\nAlice,42\nBob,7\n").expect("parse csv");
    let bytes = document_to_docx(&csv, Some("data.csv"), None).expect("export csv docx");
    assert!(bytes.starts_with(b"PK\x03\x04"));
    let parsed = parse_docx(&bytes).expect("parse csv docx");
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
    let bytes = document_to_docx(&xlsx, Some("book.xlsx"), None).expect("export xlsx docx");
    assert!(bytes.starts_with(b"PK\x03\x04"));
    let parsed = parse_docx(&bytes).expect("parse xlsx docx");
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

fn encode_png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        let mut data = Vec::with_capacity((width * height * 4) as usize);
        for _ in 0..width * height {
            data.extend_from_slice(&[200, 30, 40, 255]);
        }
        writer.write_image_data(&data).unwrap();
    }
    bytes
}

#[test]
fn local_png_images_embed_and_unsafe_paths_fall_back_to_placeholders() {
    let dir = TempDir::new("images");
    let base = dir.path.join("base");
    fs::create_dir_all(&base).expect("create base dir");
    let png = encode_png(4, 3);
    fs::write(base.join("pic.png"), &png).expect("write png");
    fs::write(dir.path.join("outside.png"), &png).expect("write outside png");

    let document = Document::new(vec![
        Block::Image {
            alt: "PNG alt".to_string(),
            src: "pic.png".to_string(),
        },
        Block::Image {
            alt: "escape".to_string(),
            src: "../outside.png".to_string(),
        },
        Block::Image {
            alt: "missing".to_string(),
            src: "missing.png".to_string(),
        },
        Block::Image {
            alt: "remote".to_string(),
            src: "https://example.com/x.png".to_string(),
        },
        Block::Paragraph(vec![
            text("before "),
            Inline::Image {
                alt: "inline alt".to_string(),
                src: "pic.png".to_string(),
            },
            text(" after"),
        ]),
    ]);
    let bytes = document_to_docx(&document, None, Some(base.as_path())).expect("export image docx");
    assert!(bytes.starts_with(b"PK\x03\x04"));

    let word = craft_docx::read(&bytes).expect("read exported docx");
    assert_eq!(word.media.len(), 1, "only the valid local PNG is embedded");
    let embedded = word.media.values().next().expect("embedded media bytes");
    assert_eq!(embedded.as_slice(), png.as_slice());

    let parsed = parse_docx(&bytes).expect("parse exported image docx");
    let mut all_texts = Vec::new();
    collect_texts(&parsed.blocks, &mut all_texts);
    for expected in [
        "[Image: escape]",
        "[Image: missing]",
        "[Image: remote]",
        "before",
        "after",
    ] {
        assert!(
            all_texts.iter().any(|value| value.contains(expected)),
            "missing {expected:?} in {all_texts:?}"
        );
    }
    assert!(
        !all_texts.iter().any(|value| value.contains("PNG alt")),
        "embedded image should not fall back to its placeholder text: {all_texts:?}"
    );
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
    let bytes = document_to_docx(&document, Some("caps"), None).expect("export capped docx");
    assert!(bytes.starts_with(b"PK\x03\x04"));
    assert!(
        bytes.len() < 2_500_000,
        "capped DOCX should stay bounded, got {} bytes",
        bytes.len()
    );
    assert!(parse_docx(&bytes).is_ok());
}
