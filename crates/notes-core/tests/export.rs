use std::fs;
use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use lopdf::Document as LopdfDocument;
use notes_core::{
    Block, Document, ExportOptions, Inline, PdfRenderer, document_to_pdf,
    document_to_pdf_with_options, page_count, parse_csv, parse_docx, parse_markdown, parse_pptx,
    parse_xlsx,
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
            header_spans: Vec::new(),
            row_spans: Vec::new(),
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
            header_spans: Vec::new(),
            row_spans: Vec::new(),
        },
    ]);
    let bytes = document_to_pdf(&document, None).expect("export capped document");
    let dir = TempDir::new("caps");
    let pdf = dir.file("out.pdf");
    fs::write(&pdf, &bytes).expect("write pdf");
    render_ok(&pdf, &dir.file("cache"), 1);
}

fn encode_png(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        let mut data = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                if (x + y) % 2 == 0 {
                    data.extend_from_slice(&[255, 0, 0, 255]);
                } else {
                    data.extend_from_slice(&[0, 0, 255, 0]);
                }
            }
        }
        writer.write_image_data(&data).unwrap();
    }
    bytes
}

const TINY_JPEG: &[u8] = &[
    0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0x00, 0x01, 0x01, 0x00, 0x00, 0x01,
    0x00, 0x01, 0x00, 0x00, 0xFF, 0xDB, 0x00, 0x43, 0x00, 0x03, 0x02, 0x02, 0x03, 0x02, 0x02, 0x03,
    0x03, 0x03, 0x03, 0x04, 0x03, 0x03, 0x04, 0x05, 0x08, 0x05, 0x05, 0x04, 0x04, 0x05, 0x0A, 0x07,
    0x07, 0x06, 0x08, 0x0C, 0x0A, 0x0C, 0x0C, 0x0B, 0x0A, 0x0B, 0x0B, 0x0D, 0x0E, 0x12, 0x10, 0x0D,
    0x0E, 0x11, 0x0E, 0x0B, 0x0B, 0x10, 0x16, 0x10, 0x11, 0x13, 0x14, 0x15, 0x15, 0x15, 0x0C, 0x0F,
    0x17, 0x18, 0x16, 0x14, 0x18, 0x12, 0x14, 0x15, 0x14, 0xFF, 0xDB, 0x00, 0x43, 0x01, 0x03, 0x04,
    0x04, 0x05, 0x04, 0x05, 0x09, 0x05, 0x05, 0x09, 0x14, 0x0D, 0x0B, 0x0D, 0x14, 0x14, 0x14, 0x14,
    0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14,
    0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14,
    0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14,
    0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00, 0x03, 0x00, 0x04, 0x03, 0x01, 0x22, 0x00, 0x02, 0x11, 0x01,
    0x03, 0x11, 0x01, 0xFF, 0xC4, 0x00, 0x1F, 0x00, 0x00, 0x01, 0x05, 0x01, 0x01, 0x01, 0x01, 0x01,
    0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07,
    0x08, 0x09, 0x0A, 0x0B, 0xFF, 0xC4, 0x00, 0xB5, 0x10, 0x00, 0x02, 0x01, 0x03, 0x03, 0x02, 0x04,
    0x03, 0x05, 0x05, 0x04, 0x04, 0x00, 0x00, 0x01, 0x7D, 0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05,
    0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xA1,
    0x08, 0x23, 0x42, 0xB1, 0xC1, 0x15, 0x52, 0xD1, 0xF0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0A,
    0x16, 0x17, 0x18, 0x19, 0x1A, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2A, 0x34, 0x35, 0x36, 0x37, 0x38,
    0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58,
    0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67, 0x68, 0x69, 0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78,
    0x79, 0x7A, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97,
    0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5,
    0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2, 0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3,
    0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9, 0xDA, 0xE1, 0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9,
    0xEA, 0xF1, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7, 0xF8, 0xF9, 0xFA, 0xFF, 0xC4, 0x00, 0x1F, 0x01,
    0x00, 0x03, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0A, 0x0B, 0xFF, 0xC4, 0x00, 0xB5,
    0x11, 0x00, 0x02, 0x01, 0x02, 0x04, 0x04, 0x03, 0x04, 0x07, 0x05, 0x04, 0x04, 0x00, 0x01, 0x02,
    0x77, 0x00, 0x01, 0x02, 0x03, 0x11, 0x04, 0x05, 0x21, 0x31, 0x06, 0x12, 0x41, 0x51, 0x07, 0x61,
    0x71, 0x13, 0x22, 0x32, 0x81, 0x08, 0x14, 0x42, 0x91, 0xA1, 0xB1, 0xC1, 0x09, 0x23, 0x33, 0x52,
    0xF0, 0x15, 0x62, 0x72, 0xD1, 0x0A, 0x16, 0x24, 0x34, 0xE1, 0x25, 0xF1, 0x17, 0x18, 0x19, 0x1A,
    0x26, 0x27, 0x28, 0x29, 0x2A, 0x35, 0x36, 0x37, 0x38, 0x39, 0x3A, 0x43, 0x44, 0x45, 0x46, 0x47,
    0x48, 0x49, 0x4A, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5A, 0x63, 0x64, 0x65, 0x66, 0x67,
    0x68, 0x69, 0x6A, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x82, 0x83, 0x84, 0x85, 0x86,
    0x87, 0x88, 0x89, 0x8A, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0xA2, 0xA3, 0xA4,
    0xA5, 0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xB2, 0xB3, 0xB4, 0xB5, 0xB6, 0xB7, 0xB8, 0xB9, 0xBA, 0xC2,
    0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCA, 0xD2, 0xD3, 0xD4, 0xD5, 0xD6, 0xD7, 0xD8, 0xD9,
    0xDA, 0xE2, 0xE3, 0xE4, 0xE5, 0xE6, 0xE7, 0xE8, 0xE9, 0xEA, 0xF2, 0xF3, 0xF4, 0xF5, 0xF6, 0xF7,
    0xF8, 0xF9, 0xFA, 0xFF, 0xDA, 0x00, 0x0C, 0x03, 0x01, 0x00, 0x02, 0x11, 0x03, 0x11, 0x00, 0x3F,
    0x00, 0xF9, 0xC9, 0x10, 0x46, 0xA4, 0x02, 0x48, 0xC9, 0x3F, 0x33, 0x13, 0xD4, 0xE7, 0xBF, 0xD7,
    0xA7, 0x6A, 0x28, 0xA2, 0xBF, 0x0E, 0x94, 0x9C, 0xDB, 0x94, 0x9D, 0xDB, 0x3F, 0xD5, 0x18, 0xC5,
    0x45, 0x28, 0xC5, 0x59, 0x23, 0xFF, 0xD9,
];

#[test]
fn local_png_and_jpeg_images_embed_and_unsafe_paths_fall_back() {
    let dir = TempDir::new("images");
    let base = dir.file("base");
    fs::create_dir_all(&base).expect("create base dir");
    fs::write(base.join("pic.png"), encode_png(4, 3)).expect("write png");
    fs::write(base.join("photo.jpg"), TINY_JPEG).expect("write jpeg");
    fs::write(dir.file("outside.png"), encode_png(4, 3)).expect("write outside png");
    fs::write(base.join("fake.png"), b"not an image").expect("write fake png");

    let document = Document::new(vec![
        Block::Image {
            alt: "PNG alt".to_string(),
            src: "pic.png".to_string(),
        },
        Block::Image {
            alt: "JPEG alt".to_string(),
            src: "photo.jpg".to_string(),
        },
        Block::Image {
            alt: "missing".to_string(),
            src: "missing.png".to_string(),
        },
        Block::Image {
            alt: "escape".to_string(),
            src: "../outside.png".to_string(),
        },
        Block::Image {
            alt: "remote".to_string(),
            src: "https://example.com/x.png".to_string(),
        },
        Block::Image {
            alt: "fake".to_string(),
            src: "fake.png".to_string(),
        },
        Block::Paragraph(vec![
            text("Inline "),
            Inline::Image {
                alt: "inline alt".to_string(),
                src: "pic.png".to_string(),
            },
            text(" after"),
        ]),
    ]);
    let options = ExportOptions {
        base_dir: Some(base),
        page_numbers: false,
    };
    let bytes = document_to_pdf_with_options(&document, None, &options).expect("export");
    let pdf = dir.file("images.pdf");
    fs::write(&pdf, &bytes).expect("write pdf");

    let loaded = LopdfDocument::load(&pdf).expect("valid PDF");
    let mut image_xobjects = Vec::new();
    for object in loaded.objects.values() {
        if let Ok(stream) = object.as_stream()
            && stream.dict.get(b"Subtype").and_then(|v| v.as_name()).ok()
                == Some(b"Image".as_slice())
        {
            image_xobjects.push(stream.dict.clone());
        }
    }
    assert_eq!(
        image_xobjects.len(),
        2,
        "only the PNG and JPEG should be embedded (and deduplicated)"
    );
    let has_png = image_xobjects.iter().any(|dict| {
        dict.get(b"Width").and_then(|v| v.as_i64()).ok() == Some(4)
            && dict.get(b"Height").and_then(|v| v.as_i64()).ok() == Some(3)
            && dict.get(b"Filter").and_then(|v| v.as_name()).ok() == Some(b"FlateDecode".as_slice())
            && dict.get(b"ColorSpace").and_then(|v| v.as_name()).ok()
                == Some(b"DeviceRGB".as_slice())
    });
    let has_jpeg = image_xobjects.iter().any(|dict| {
        dict.get(b"Width").and_then(|v| v.as_i64()).ok() == Some(4)
            && dict.get(b"Height").and_then(|v| v.as_i64()).ok() == Some(3)
            && dict.get(b"Filter").and_then(|v| v.as_name()).ok() == Some(b"DCTDecode".as_slice())
            && dict.get(b"ColorSpace").and_then(|v| v.as_name()).ok()
                == Some(b"DeviceRGB".as_slice())
    });
    assert!(has_png, "expected FlateDecode RGB PNG XObject");
    assert!(has_jpeg, "expected DCTDecode RGB JPEG XObject");

    let page_id = *loaded.get_pages().get(&1).expect("page 1");
    let page = loaded.get_dictionary(page_id).expect("page dict");
    let resources_ref = page
        .get(b"Resources")
        .and_then(|v| v.as_reference())
        .expect("resources ref");
    let resources = loaded.get_dictionary(resources_ref).expect("resources");
    let xobjects = resources
        .get(b"XObject")
        .and_then(|v| v.as_dict())
        .expect("xobject dict");
    assert_eq!(xobjects.len(), 2);

    if let Some(text) = pdf_text(&pdf) {
        for expected in [
            "[Image: missing]",
            "[Image: escape]",
            "[Image: remote]",
            "[Image: fake]",
            "Inline",
            "after",
        ] {
            assert!(
                text.contains(expected),
                "pdftotext should contain {expected:?}, got: {text:?}"
            );
        }
        assert!(!text.contains("PNG alt"), "got: {text:?}");
        assert!(!text.contains("JPEG alt"), "got: {text:?}");
        assert!(!text.contains("inline alt"), "got: {text:?}");
    }
    render_ok(&pdf, &dir.file("cache"), 1);
}

#[test]
fn links_become_clickable_annotations_and_invalid_urls_do_not() {
    let long_text = "Long Link Text ".repeat(30);
    let document = Document::new(vec![
        Block::Paragraph(vec![
            text("See "),
            Inline::Link {
                text: vec![text("Example")],
                url: "https://example.com".to_string(),
            },
            text(" and "),
            Inline::Link {
                text: vec![text("Mail")],
                url: "mailto:test@example.com".to_string(),
            },
            text(" and "),
            Inline::Link {
                text: vec![text("Bad")],
                url: "not a url".to_string(),
            },
        ]),
        Block::Paragraph(vec![Inline::Link {
            text: vec![text(&long_text)],
            url: "http://example.com/long".to_string(),
        }]),
    ]);
    let options = ExportOptions {
        base_dir: None,
        page_numbers: false,
    };
    let bytes = document_to_pdf_with_options(&document, None, &options).expect("export");
    let dir = TempDir::new("links");
    let pdf = dir.file("links.pdf");
    fs::write(&pdf, &bytes).expect("write pdf");

    let loaded = LopdfDocument::load(&pdf).expect("valid PDF");
    let page_id = *loaded.get_pages().get(&1).expect("page 1");
    let page = loaded.get_dictionary(page_id).expect("page dict");
    let annots = page
        .get(b"Annots")
        .and_then(|v| v.as_array())
        .expect("annots");
    let mut uris = Vec::new();
    for annot_ref in annots {
        let annot = loaded
            .get_dictionary(annot_ref.as_reference().expect("annotation ref"))
            .expect("annotation dict");
        assert_eq!(
            annot.get(b"Subtype").and_then(|v| v.as_name()).ok(),
            Some(b"Link".as_slice())
        );
        let action = annot
            .get(b"A")
            .and_then(|v| v.as_dict())
            .expect("action dict");
        assert_eq!(
            action.get(b"S").and_then(|v| v.as_name()).ok(),
            Some(b"URI".as_slice())
        );
        let uri = action
            .get(b"URI")
            .and_then(|v| v.as_str())
            .expect("uri string");
        uris.push(String::from_utf8_lossy(uri).into_owned());
        let rect = annot.get(b"Rect").and_then(|v| v.as_array()).expect("rect");
        assert_eq!(rect.len(), 4);
        let x1 = rect[0].as_float_f64().expect("x1");
        let y1 = rect[1].as_float_f64().expect("y1");
        let x2 = rect[2].as_float_f64().expect("x2");
        let y2 = rect[3].as_float_f64().expect("y2");
        assert!(
            x1 >= 0.0 && x2 <= 595.5 && x2 > x1,
            "bad rect x: {x1}..{x2}"
        );
        assert!(
            y1 >= 0.0 && y2 <= 842.0 && y2 > y1,
            "bad rect y: {y1}..{y2}"
        );
        assert_eq!(
            annot
                .get(b"Border")
                .and_then(|v| v.as_array())
                .expect("border")
                .len(),
            3
        );
    }
    assert_eq!(
        uris.iter()
            .filter(|uri| *uri == "https://example.com")
            .count(),
        1
    );
    assert_eq!(
        uris.iter()
            .filter(|uri| *uri == "mailto:test@example.com")
            .count(),
        1
    );
    assert!(
        uris.iter()
            .filter(|uri| *uri == "http://example.com/long")
            .count()
            >= 2,
        "wrapped link should produce multiple annotations, got {uris:?}"
    );
    assert!(!uris.iter().any(|uri| uri == "not a url"));
    assert_eq!(uris.len(), annots.len());

    if let Some(text) = pdf_text(&pdf) {
        for expected in ["Example", "Mail", "Bad", "Long Link Text"] {
            assert!(
                text.contains(expected),
                "pdftotext should contain {expected:?}, got: {text:?}"
            );
        }
    }
    render_ok(&pdf, &dir.file("cache"), 1);
}

#[test]
fn page_numbers_footer_can_be_enabled_or_disabled() {
    let single = Document::new(vec![Block::Paragraph(vec![text("Hello page")])]);
    let bytes = document_to_pdf(&single, None).expect("export single");
    let dir = TempDir::new("page-numbers");
    let single_pdf = dir.file("single.pdf");
    fs::write(&single_pdf, &bytes).expect("write pdf");
    if let Some(text) = pdf_text(&single_pdf) {
        assert!(text.contains("1 / 1"), "got: {text:?}");
    }
    render_ok(&single_pdf, &dir.file("cache"), 1);

    let mut markdown = String::new();
    for index in 0..120 {
        markdown.push_str(&format!(
            "Paragraph number {index} with enough repeated content to wrap across lines and fill pages.\n\n"
        ));
    }
    let long = parse_markdown(&markdown).expect("parse markdown");
    let bytes = document_to_pdf(&long, None).expect("export long");
    let long_pdf = dir.file("long.pdf");
    fs::write(&long_pdf, &bytes).expect("write long pdf");
    let pages = page_count(&long_pdf).expect("page count");
    assert!(pages > 1, "expected multiple pages, got {pages}");
    if let Some(text) = pdf_text(&long_pdf) {
        assert!(text.contains(&format!("1 / {pages}")), "got: {text:?}");
        assert!(
            text.contains(&format!("{pages} / {pages}")),
            "got: {text:?}"
        );
    }
    render_ok(&long_pdf, &dir.file("cache"), pages);

    let options = ExportOptions {
        base_dir: None,
        page_numbers: false,
    };
    let bytes = document_to_pdf_with_options(&single, None, &options).expect("export no numbers");
    let no_numbers_pdf = dir.file("no-numbers.pdf");
    fs::write(&no_numbers_pdf, &bytes).expect("write pdf");
    if let Some(text) = pdf_text(&no_numbers_pdf) {
        assert!(!text.contains("1 / 1"), "unexpected footer: {text:?}");
    }
    render_ok(&no_numbers_pdf, &dir.file("cache"), 1);
}
