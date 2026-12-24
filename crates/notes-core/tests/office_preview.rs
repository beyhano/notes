use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use craft_wordmodel::{CharProps, Document as WordDocument, Paragraph, para_block};
use notes_core::{
    Block, CoreError, Document, Inline, convert_docx_to_pdf_with_wordcraft, convert_office_to_pdf,
    convert_pptx_to_pdf_with_deckcraft, convert_xlsx_to_pdf_with_gridcraft, document_to_pptx,
    document_to_xlsx, page_count,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(name: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "notes-core-office-preview-it-{name}-{}-{id}",
            std::process::id()
        ));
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

fn write_docx_fixture(path: &Path, body: &str) {
    let mut word_doc = WordDocument::new();
    word_doc.body.clear();
    word_doc
        .body
        .push(para_block(Paragraph::with_text(body, CharProps::default())));
    let bytes = craft_docx::write(&word_doc).expect("craft-docx write");
    assert!(
        craft_docx::read(&bytes).is_ok(),
        "fixture must be a valid DOCX archive"
    );
    fs::write(path, bytes).expect("write docx fixture");
}

fn fixture_document(body: &str) -> Document {
    Document::new(vec![
        Block::Heading {
            level: 1,
            inlines: vec![Inline::Text("Visual preview fixture".to_string())],
        },
        Block::Paragraph(vec![Inline::Text(body.to_string())]),
        Block::Table {
            headers: vec![
                vec![Inline::Text("Name".to_string())],
                vec![Inline::Text("Value".to_string())],
            ],
            rows: vec![vec![
                vec![Inline::Text("Alpha".to_string())],
                vec![Inline::Text(body.to_string())],
            ]],
            header_spans: Vec::new(),
            row_spans: Vec::new(),
        },
    ])
}

fn write_xlsx_fixture(path: &Path, body: &str) {
    let bytes = document_to_xlsx(&fixture_document(body), Some("GridCraft fixture"))
        .expect("document_to_xlsx");
    assert_eq!(&bytes[..2], b"PK", "fixture must be a ZIP archive");
    fs::write(path, bytes).expect("write xlsx fixture");
}

fn write_pptx_fixture(path: &Path, body: &str) {
    let bytes = document_to_pptx(&fixture_document(body), Some("DeckCraft fixture"), None)
        .expect("document_to_pptx");
    assert_eq!(&bytes[..2], b"PK", "fixture must be a ZIP archive");
    fs::write(path, bytes).expect("write pptx fixture");
}

fn pdf_header(path: &Path) -> Vec<u8> {
    let bytes = fs::read(path).expect("read converted PDF");
    bytes.into_iter().take(5).collect()
}

fn pdf_text(path: &Path) -> Option<String> {
    let output = Command::new("pdftotext")
        .arg(path)
        .arg("-")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn leftover_temp_entries(cache: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(cache) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".tmp-") || name.starts_with("tmp-"))
        .collect()
}

#[test]
fn rejects_unsupported_extension_and_missing_source_without_libreoffice() {
    let temp = TempDir::new("reject");
    let cache = temp.path.join("cache");
    let text = temp.path.join("note.txt");
    fs::write(&text, b"plain text").expect("write text");
    let err = convert_office_to_pdf(&text, &cache).unwrap_err();
    assert!(matches!(err, CoreError::InvalidPath(_)));

    let missing = temp.path.join("missing.docx");
    let err = convert_office_to_pdf(&missing, &cache).unwrap_err();
    assert!(matches!(err, CoreError::NotFound(_)));
}

#[test]
fn wordcraft_converts_docx_without_libreoffice_and_caches() {
    let temp = TempDir::new("wordcraft");
    let cache = temp.path.join("cache");
    let source = temp.path.join("wordcraft-sample.docx");
    let needle = "WordCraft visual preview verification 4242";
    write_docx_fixture(&source, needle);

    let first = convert_docx_to_pdf_with_wordcraft(&source, &cache)
        .expect("convert docx with bundled WordCraft");
    assert!(first.is_file(), "converted cache PDF should exist");
    assert_eq!(pdf_header(&first), b"%PDF-");
    assert_eq!(first.extension().and_then(|ext| ext.to_str()), Some("pdf"));
    assert!(
        fs::metadata(&first).expect("metadata").len() > 1000,
        "rendered PDF should not be empty"
    );
    if let Some(text) = pdf_text(&first) {
        assert!(
            text.contains(needle),
            "expected {needle:?} in extracted PDF text: {text:?}"
        );
    }

    let mtime_before = fs::metadata(&first)
        .expect("metadata")
        .modified()
        .expect("mtime");
    let via_office = convert_office_to_pdf(&source, &cache).expect("WordCraft priority path");
    assert_eq!(
        via_office, first,
        "convert_office_to_pdf should use the WordCraft cache entry for DOCX"
    );
    let mtime_after = fs::metadata(&via_office)
        .expect("metadata")
        .modified()
        .expect("mtime");
    assert_eq!(mtime_after, mtime_before, "cache hit must not rewrite PDF");
    let cached =
        convert_docx_to_pdf_with_wordcraft(&source, &cache).expect("direct WordCraft cache hit");
    assert_eq!(cached, first);

    let leftovers = leftover_temp_entries(&cache);
    assert!(
        leftovers.is_empty(),
        "temporary files remained: {leftovers:?}"
    );

    std::thread::sleep(std::time::Duration::from_millis(20));
    write_docx_fixture(
        &source,
        "Changed WordCraft visual preview document with more text",
    );
    let changed = convert_office_to_pdf(&source, &cache).expect("reconvert changed docx");
    assert_ne!(
        changed, first,
        "changed source must produce a new cache key"
    );
    assert!(changed.is_file());
    assert_eq!(pdf_header(&changed), b"%PDF-");
}

#[test]
fn gridcraft_converts_xlsx_without_external_tools_and_caches() {
    let temp = TempDir::new("gridcraft");
    let cache = temp.path.join("cache");
    let source = temp.path.join("gridcraft-sample.xlsx");
    write_xlsx_fixture(&source, "GridCraft visual preview verification 5151");

    let first = convert_xlsx_to_pdf_with_gridcraft(&source, &cache)
        .expect("convert xlsx with bundled GridCraft");
    assert!(first.is_file(), "converted cache PDF should exist");
    assert_eq!(pdf_header(&first), b"%PDF-");
    assert_eq!(first.extension().and_then(|ext| ext.to_str()), Some("pdf"));
    let pages = page_count(&first).expect("page count of converted PDF");
    assert!(pages > 0, "converted PDF should have at least one page");

    let mtime_before = fs::metadata(&first)
        .expect("metadata")
        .modified()
        .expect("mtime");
    let via_office = convert_office_to_pdf(&source, &cache).expect("GridCraft dispatch");
    assert_eq!(
        via_office, first,
        "convert_office_to_pdf should use the GridCraft cache entry for XLSX"
    );
    let second = convert_xlsx_to_pdf_with_gridcraft(&source, &cache).expect("cache hit");
    assert_eq!(second, first, "unchanged source should reuse cached PDF");
    let mtime_after = fs::metadata(&second)
        .expect("metadata")
        .modified()
        .expect("mtime");
    assert_eq!(mtime_after, mtime_before, "cache hit must not rewrite PDF");

    let leftovers = leftover_temp_entries(&cache);
    assert!(
        leftovers.is_empty(),
        "temporary files remained: {leftovers:?}"
    );

    std::thread::sleep(std::time::Duration::from_millis(20));
    write_xlsx_fixture(
        &source,
        "Changed GridCraft visual preview document with more text",
    );
    let changed = convert_office_to_pdf(&source, &cache).expect("reconvert changed xlsx");
    assert_ne!(
        changed, first,
        "changed source must produce a new cache key"
    );
    assert!(changed.is_file());
    assert_eq!(pdf_header(&changed), b"%PDF-");
    assert!(page_count(&changed).expect("page count") > 0);
}

#[test]
fn deckcraft_converts_pptx_without_external_tools_and_caches() {
    let temp = TempDir::new("deckcraft");
    let cache = temp.path.join("cache");
    let source = temp.path.join("deckcraft-sample.pptx");
    write_pptx_fixture(&source, "DeckCraft visual preview verification 6262");

    let first = convert_pptx_to_pdf_with_deckcraft(&source, &cache)
        .expect("convert pptx with bundled DeckCraft");
    assert!(first.is_file(), "converted cache PDF should exist");
    assert_eq!(pdf_header(&first), b"%PDF-");
    assert_eq!(first.extension().and_then(|ext| ext.to_str()), Some("pdf"));
    let pages = page_count(&first).expect("page count of converted PDF");
    assert!(pages > 0, "converted PDF should have at least one page");

    let mtime_before = fs::metadata(&first)
        .expect("metadata")
        .modified()
        .expect("mtime");
    let via_office = convert_office_to_pdf(&source, &cache).expect("DeckCraft dispatch");
    assert_eq!(
        via_office, first,
        "convert_office_to_pdf should use the DeckCraft cache entry for PPTX"
    );
    let second = convert_pptx_to_pdf_with_deckcraft(&source, &cache).expect("cache hit");
    assert_eq!(second, first, "unchanged source should reuse cached PDF");
    let mtime_after = fs::metadata(&second)
        .expect("metadata")
        .modified()
        .expect("mtime");
    assert_eq!(mtime_after, mtime_before, "cache hit must not rewrite PDF");

    let leftovers = leftover_temp_entries(&cache);
    assert!(
        leftovers.is_empty(),
        "temporary files remained: {leftovers:?}"
    );

    std::thread::sleep(std::time::Duration::from_millis(20));
    write_pptx_fixture(
        &source,
        "Changed DeckCraft visual preview document with more text",
    );
    let changed = convert_office_to_pdf(&source, &cache).expect("reconvert changed pptx");
    assert_ne!(
        changed, first,
        "changed source must produce a new cache key"
    );
    assert!(changed.is_file());
    assert_eq!(pdf_header(&changed), b"%PDF-");
    assert!(page_count(&changed).expect("page count") > 0);
}

#[test]
fn garbage_docx_fails_cleanly() {
    let temp = TempDir::new("garbage");
    let cache = temp.path.join("cache");
    let source = temp.path.join("garbage.docx");
    fs::write(&source, b"this is not an office archive").expect("write garbage");
    let err = convert_office_to_pdf(&source, &cache).unwrap_err();
    assert!(
        matches!(err, CoreError::Parse(_)),
        "unexpected error: {err:?}"
    );
    let message = err.to_string();
    assert!(
        message.contains("WordCraft"),
        "missing WordCraft reason: {message}"
    );
    assert!(
        !message.contains("LibreOffice"),
        "DOCX must not fall back to LibreOffice: {message}"
    );
}

#[test]
fn garbage_xlsx_fails_cleanly() {
    let temp = TempDir::new("garbage-xlsx");
    let cache = temp.path.join("cache");
    let source = temp.path.join("garbage.xlsx");
    fs::write(&source, b"this is not an office archive").expect("write garbage");
    let err = convert_office_to_pdf(&source, &cache).unwrap_err();
    assert!(
        matches!(err, CoreError::Parse(_)),
        "unexpected error: {err:?}"
    );
    let message = err.to_string();
    assert!(
        message.contains("GridCraft"),
        "missing GridCraft reason: {message}"
    );
    assert!(
        !message.contains("LibreOffice") && !message.contains("soffice"),
        "XLSX must not mention LibreOffice: {message}"
    );

    let corrupt = temp.path.join("corrupt.xlsx");
    fs::write(&corrupt, b"PK\x03\x04corrupt-zip").expect("write corrupt zip");
    let err = convert_office_to_pdf(&corrupt, &cache).unwrap_err();
    assert!(
        matches!(err, CoreError::Parse(_)),
        "unexpected error: {err:?}"
    );
    let message = err.to_string();
    assert!(
        message.contains("GridCraft"),
        "missing GridCraft reason: {message}"
    );
    assert!(
        !message.contains("LibreOffice"),
        "XLSX must not mention LibreOffice: {message}"
    );
}

#[test]
fn garbage_pptx_fails_cleanly() {
    let temp = TempDir::new("garbage-pptx");
    let cache = temp.path.join("cache");
    let source = temp.path.join("garbage.pptx");
    fs::write(&source, b"this is not an office archive").expect("write garbage");
    let err = convert_office_to_pdf(&source, &cache).unwrap_err();
    assert!(
        matches!(err, CoreError::Parse(_)),
        "unexpected error: {err:?}"
    );
    let message = err.to_string();
    assert!(
        message.contains("DeckCraft"),
        "missing DeckCraft reason: {message}"
    );
    assert!(
        !message.contains("LibreOffice") && !message.contains("soffice"),
        "PPTX must not mention LibreOffice: {message}"
    );

    let corrupt = temp.path.join("corrupt.pptx");
    fs::write(&corrupt, b"PK\x03\x04corrupt-zip").expect("write corrupt zip");
    let err = convert_office_to_pdf(&corrupt, &cache).unwrap_err();
    assert!(
        matches!(err, CoreError::Parse(_)),
        "unexpected error: {err:?}"
    );
    let message = err.to_string();
    assert!(
        message.contains("DeckCraft"),
        "missing DeckCraft reason: {message}"
    );
    assert!(
        !message.contains("LibreOffice"),
        "PPTX must not mention LibreOffice: {message}"
    );
}
