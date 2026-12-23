use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use craft_wordmodel::{CharProps, Document as WordDocument, Paragraph, para_block};
use notes_core::{
    CoreError, convert_docx_to_pdf_with_wordcraft, convert_office_to_pdf,
    convert_office_to_pdf_with_tool, page_count,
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

fn pdf_header(path: &Path) -> Vec<u8> {
    let bytes = fs::read(path).expect("read converted PDF");
    bytes.into_iter().take(5).collect()
}

fn libreoffice_executable() -> Option<&'static str> {
    ["soffice", "libreoffice"].into_iter().find(|tool| {
        Command::new(tool)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    })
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
fn reports_missing_tool_with_explicit_executable_name() {
    let temp = TempDir::new("missing-tool");
    let cache = temp.path.join("cache");
    let source = temp.path.join("sample.docx");
    fs::write(&source, b"PK\x03\x04placeholder").expect("write placeholder");
    let err = convert_office_to_pdf_with_tool(
        &source,
        &cache,
        OsStr::new("notes-definitely-not-soffice"),
    )
    .unwrap_err();
    assert!(matches!(
        err,
        CoreError::OfficeToolMissing(tool) if tool == "notes-definitely-not-soffice"
    ));
}

#[test]
fn converts_docx_to_cached_pdf_and_reconverts_changed_source() {
    let Some(tool) = libreoffice_executable() else {
        eprintln!("skipping LibreOffice conversion test: soffice/libreoffice not available");
        return;
    };
    let temp = TempDir::new("convert");
    let cache = temp.path.join("cache");
    let source = temp.path.join("sample.docx");
    write_docx_fixture(&source, "Visual preview test document");

    let first = convert_office_to_pdf_with_tool(&source, &cache, tool)
        .expect("convert docx with LibreOffice");
    assert!(first.is_file(), "converted cache PDF should exist");
    assert_eq!(pdf_header(&first), b"%PDF-");
    assert_eq!(first.extension().and_then(|ext| ext.to_str()), Some("pdf"));
    let pages = page_count(&first).expect("page count of converted PDF");
    assert!(pages > 0, "converted PDF should have at least one page");

    let mtime_before = fs::metadata(&first)
        .expect("metadata")
        .modified()
        .expect("mtime");
    let second = convert_office_to_pdf_with_tool(&source, &cache, tool).expect("cache hit");
    assert_eq!(second, first, "unchanged source should reuse cached PDF");
    let mtime_after = fs::metadata(&second)
        .expect("metadata")
        .modified()
        .expect("mtime");
    assert_eq!(mtime_after, mtime_before, "cache hit must not rewrite PDF");

    // A cache hit returns before tool resolution, even with a missing tool.
    let cached = convert_office_to_pdf_with_tool(
        &source,
        &cache,
        OsStr::new("notes-definitely-not-soffice"),
    )
    .expect("cache hit must not invoke the converter");
    assert_eq!(cached, first);

    // No temporary profile/output directories should remain in the cache root.
    let leftovers: Vec<String> = fs::read_dir(&cache)
        .expect("read cache dir")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("tmp-office-") || name.starts_with(".tmp-office-"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "temporary files remained: {leftovers:?}"
    );

    std::thread::sleep(std::time::Duration::from_millis(20));
    write_docx_fixture(
        &source,
        "Changed visual preview test document with more text",
    );
    let changed =
        convert_office_to_pdf_with_tool(&source, &cache, tool).expect("reconvert changed docx");
    assert_ne!(
        changed, first,
        "changed source must produce a new cache key"
    );
    assert!(changed.is_file());
    assert_eq!(pdf_header(&changed), b"%PDF-");
    assert!(page_count(&changed).expect("page count") > 0);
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

    let leftovers: Vec<String> = fs::read_dir(&cache)
        .expect("read cache dir")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with("tmp-office-") || name.starts_with(".tmp-office-"))
        .collect();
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
        message.contains("LibreOffice"),
        "missing LibreOffice reason: {message}"
    );
}
