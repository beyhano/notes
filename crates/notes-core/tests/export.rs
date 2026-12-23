use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use lopdf::Document as LopdfDocument;
use notes_core::{
    Block, Document, Inline, PdfRenderer, document_to_pdf, page_count, parse_csv, parse_docx,
    parse_markdown, parse_pptx, parse_xlsx,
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
            std::env::temp_dir().join(format!("notes-export-{name}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn pdf_text(path: &Path) -> Option<String> {
    let output = Command::new("pdftotext").arg(path).arg("-").output().ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn render_ok(pdf: &Path, cache: &Path, page: usize) {
    let rendered = PdfRenderer::new(cache)
        .render_page(pdf, page, 72)
        .expect("exported PDF should render");
    let bytes = fs::read(rendered).expect("read rendered PNG");
    assert_eq!(&bytes[..4], b"\x89PNG");
}

fn text(value: &str) -> Inline {
    Inline::Text(value.to_string())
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
fn markdown_exports_to_valid_pdf_with_turkish_text_and_small_fonts() {
    let markdown = r#"# Merhaba Şğİıöç

Bu bir **kalın** ve *italik* metin. Ayrıca `kod` ve [bağlantı](https://example.com) var.

- Birinci madde
- İkinci madde

1. İlk
2. İkinci

> Alıntı satırı

| Başlık A | Başlık B |
| --- | --- |
| Hücre 1 | Hücre 2 |

```rust
fn main() { println!("merhaba"); }
```

---
"#;
    let document = parse_markdown(markdown).expect("parse markdown");
    let bytes = document_to_pdf(&document, Some("Test Belgesi")).expect("export");
    assert!(
        bytes.len() < 500_000,
        "small document should produce a small PDF, got {} bytes",
        bytes.len()
    );

    let dir = TempDir::new("markdown");
    let pdf = dir.file("out.pdf");
    fs::write(&pdf, &bytes).expect("write pdf");

    let loaded = LopdfDocument::load(&pdf).expect("valid PDF");
    assert_eq!(loaded.get_pages().len(), 1);
    let page_id = *loaded.get_pages().get(&1).unwrap();
    let page = loaded.get_dictionary(page_id).unwrap();
    let media_box = page.get(b"MediaBox").unwrap().as_array().unwrap();
    let width = media_box[2].as_float_f64().unwrap();
    let height = media_box[3].as_float_f64().unwrap();
    assert!((width - 595.28).abs() < 0.1);
    assert!((height - 841.89).abs() < 0.1);

    // Embedded subset fonts: Type0/CIDFontType2 and small FontFile2 streams.
    let mut font_file_count = 0usize;
    let mut type0_count = 0usize;
    let mut cid_count = 0usize;
    for object in loaded.objects.values() {
        if let Ok(stream) = object.as_stream()
            && stream.dict.get(b"Length1").is_ok()
        {
            font_file_count += 1;
            let data = stream.get_plain_content().unwrap();
            assert!(
                data.len() < 80_000,
                "subset font should be small, got {} bytes",
                data.len()
            );
            assert!(
                data.starts_with(&[0x00, 0x01, 0x00, 0x00])
                    || data.starts_with(b"OTTO")
                    || data.starts_with(b"true"),
                "FontFile2 should be a TrueType/OpenType font"
            );
        }
        if let Ok(dict) = object.as_dict()
            && let Ok(subtype) = dict.get(b"Subtype").and_then(|v| v.as_name())
        {
            if subtype == b"Type0" {
                type0_count += 1;
            } else if subtype == b"CIDFontType2" {
                cid_count += 1;
            }
        }
    }
    assert!(
        font_file_count >= 3,
        "expected regular/bold/italic/mono subsets"
    );
    assert_eq!(type0_count, font_file_count);
    assert_eq!(cid_count, font_file_count);

    if let Some(text) = pdf_text(&pdf) {
        for expected in [
            "Merhaba Şğİıöç",
            "kalın",
            "italik",
            "kod",
            "bağlantı",
            "Birinci madde",
            "İkinci madde",
            "İlk",
            "Alıntı satırı",
            "Başlık A",
            "Başlık B",
            "Hücre 1",
            "Hücre 2",
            "merhaba",
        ] {
            assert!(
                text.contains(expected),
                "pdftotext should contain {expected:?}, got: {text:?}"
            );
        }
    }
    render_ok(&pdf, &dir.file("cache"), 1);
}

#[test]
fn long_document_splits_across_pages_without_losing_text() {
    let mut markdown = String::new();
    markdown.push_str("# Start Marker\n\n");
    for index in 0..160 {
        markdown.push_str(&format!(
            "Paragraph number {index} with some repeated content to fill the page width and wrap across lines.\n\n"
        ));
    }
    markdown.push_str("Final Marker Şğİıöç\n");
    let document = parse_markdown(&markdown).expect("parse markdown");
    let bytes = document_to_pdf(&document, None).expect("export");
    let dir = TempDir::new("multi");
    let pdf = dir.file("out.pdf");
    fs::write(&pdf, &bytes).expect("write pdf");
    let pages = page_count(&pdf).expect("page count");
    assert!(pages > 1, "expected multiple pages, got {pages}");
    if let Some(text) = pdf_text(&pdf) {
        assert!(text.contains("Start Marker"), "got: {text:?}");
        assert!(text.contains("Final Marker Şğİıöç"), "got: {text:?}");
        assert!(text.contains("Paragraph number 80"), "got: {text:?}");
    }
    render_ok(&pdf, &dir.file("cache"), 1);
    render_ok(&pdf, &dir.file("cache"), pages);
}

#[test]
fn csv_document_exports_table_cells() {
    let document = parse_csv(b"Name,Value\nAlice,42\nBob,7\n").expect("parse csv");
    let bytes = document_to_pdf(&document, Some("data.csv")).expect("export");
    let dir = TempDir::new("csv");
    let pdf = dir.file("out.pdf");
    fs::write(&pdf, &bytes).expect("write pdf");
    if let Some(text) = pdf_text(&pdf) {
        for expected in ["Name", "Value", "Alice", "42", "Bob", "7"] {
            assert!(text.contains(expected), "missing {expected:?} in {text:?}");
        }
    }
    render_ok(&pdf, &dir.file("cache"), 1);
}

#[test]
fn all_blocks_and_long_text_export_without_panics() {
    let long_word = "A".repeat(5000);
    let document = Document::new(vec![
        Block::Heading {
            level: 1,
            inlines: vec![text("Başlık")],
        },
        Block::Heading {
            level: 3,
            inlines: vec![text("Alt başlık")],
        },
        Block::Paragraph(vec![
            text("Normal "),
            Inline::Bold(vec![text("kalın ")]),
            Inline::Italic(vec![text("italik ")]),
            Inline::Strikethrough(vec![text("üstü çizili ")]),
            Inline::Code("kod".to_string()),
            Inline::LineBreak,
            text(&long_word),
        ]),
        Block::CodeBlock {
            lang: Some("txt".to_string()),
            code: "line one\n\tindented line\n".to_string(),
        },
        Block::List {
            ordered: true,
            start: Some(3),
            items: vec![
                vec![Block::Paragraph(vec![text("madde üç")])],
                vec![
                    Block::Paragraph(vec![text("madde dört")]),
                    Block::List {
                        ordered: false,
                        start: None,
                        items: vec![vec![Block::Paragraph(vec![text("iç madde")])]],
                    },
                ],
            ],
        },
        Block::BlockQuote(vec![Block::Paragraph(vec![text("alıntı")])]),
        Block::Table {
            headers: vec![vec![text("H1")], vec![text("H2")]],
            rows: vec![vec![vec![text("A")], vec![text("B")]]],
        },
        Block::Image {
            alt: "resim açıklaması".to_string(),
            src: "image.png".to_string(),
        },
        Block::ThematicBreak,
        Block::Paragraph(vec![text("son paragraf")]),
    ]);
    let bytes = document_to_pdf(&document, None).expect("export");
    let dir = TempDir::new("blocks");
    let pdf = dir.file("out.pdf");
    fs::write(&pdf, &bytes).expect("write pdf");
    if let Some(text) = pdf_text(&pdf) {
        for expected in [
            "Başlık",
            "Alt başlık",
            "kalın",
            "italik",
            "üstü çizili",
            "kod",
            "madde üç",
            "madde dört",
            "iç madde",
            "alıntı",
            "H1",
            "resim açıklaması",
            "son paragraf",
        ] {
            assert!(
                text.contains(expected),
                "pdftotext should contain {expected:?}, got: {text:?}"
            );
        }
    }
    render_ok(&pdf, &dir.file("cache"), 1);
}

#[test]
fn empty_document_still_produces_a_valid_page() {
    let bytes = document_to_pdf(&Document::default(), None).expect("export empty");
    let dir = TempDir::new("empty");
    let pdf = dir.file("out.pdf");
    fs::write(&pdf, &bytes).expect("write pdf");
    let loaded = LopdfDocument::load(&pdf).expect("valid PDF");
    assert_eq!(loaded.get_pages().len(), 1);
    assert!(
        bytes.len() < 50_000,
        "empty PDF should be tiny, got {}",
        bytes.len()
    );
    render_ok(&pdf, &dir.file("cache"), 1);
}

#[test]
fn office_documents_export_to_pdf() {
    let dir = TempDir::new("office");

    let docx_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p>
      <w:pPr><w:pStyle w:val="Heading1"/></w:pPr>
      <w:r><w:t>Word Başlık</w:t></w:r>
    </w:p>
    <w:p><w:r><w:t>Word paragraph text</w:t></w:r></w:p>
  </w:body>
</w:document>"#;
    let docx = parse_docx(&make_zip(&[("word/document.xml", docx_xml)])).expect("parse docx");
    let bytes = document_to_pdf(&docx, Some("doc.docx")).expect("export docx");
    let docx_pdf = dir.file("docx.pdf");
    fs::write(&docx_pdf, &bytes).expect("write docx pdf");
    if let Some(text) = pdf_text(&docx_pdf) {
        assert!(text.contains("Word Başlık"), "got: {text:?}");
        assert!(text.contains("Word paragraph text"), "got: {text:?}");
    }
    render_ok(&docx_pdf, &dir.file("cache"), 1);

    let workbook = r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="Sheet1" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="worksheet" Target="worksheets/sheet1.xml"/>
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
    let bytes = document_to_pdf(&xlsx, Some("book.xlsx")).expect("export xlsx");
    let xlsx_pdf = dir.file("xlsx.pdf");
    fs::write(&xlsx_pdf, &bytes).expect("write xlsx pdf");
    if let Some(text) = pdf_text(&xlsx_pdf) {
        for expected in ["Product", "Price", "Kalem", "42"] {
            assert!(text.contains(expected), "missing {expected:?} in {text:?}");
        }
    }
    render_ok(&xlsx_pdf, &dir.file("cache"), 1);

    let slide = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
       xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:cSld><p:spTree><p:sp><p:txBody>
    <a:p><a:r><a:rPr b="1"/><a:t>Slide Başlık</a:t></a:r></a:p>
    <a:p><a:r><a:t>Slide body text</a:t></a:r></a:p>
  </p:txBody></p:sp></p:spTree></p:cSld>
</p:sld>"#;
    let pptx = parse_pptx(&make_zip(&[("ppt/slides/slide1.xml", slide)])).expect("parse pptx");
    let bytes = document_to_pdf(&pptx, Some("deck.pptx")).expect("export pptx");
    let pptx_pdf = dir.file("pptx.pdf");
    fs::write(&pptx_pdf, &bytes).expect("write pptx pdf");
    if let Some(text) = pdf_text(&pptx_pdf) {
        assert!(text.contains("Slide Başlık"), "got: {text:?}");
        assert!(text.contains("Slide body text"), "got: {text:?}");
    }
    render_ok(&pptx_pdf, &dir.file("cache"), 1);
}

#[test]
fn deep_nesting_and_wide_tables_are_capped_without_panicking() {
    let mut block = Block::Paragraph(vec![text("deep leaf")]);
    for _ in 0..40 {
        block = Block::BlockQuote(vec![block]);
    }
    let wide_headers: Vec<Vec<Inline>> = (0..40).map(|i| vec![text(&format!("H{i}"))]).collect();
    let wide_row: Vec<Vec<Inline>> = (0..40).map(|i| vec![text(&format!("C{i}"))]).collect();
    let document = Document::new(vec![
        block,
        Block::Table {
            headers: wide_headers,
            rows: vec![wide_row],
        },
    ]);
    let bytes = document_to_pdf(&document, None).expect("export capped document");
    let dir = TempDir::new("caps");
    let pdf = dir.file("out.pdf");
    fs::write(&pdf, &bytes).expect("write pdf");
    render_ok(&pdf, &dir.file("cache"), 1);
}
