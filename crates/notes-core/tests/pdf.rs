use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use notes_core::{CoreError, PdfRenderer, page_count};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(name: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "notes-core-pdf-it-{name}-{}-{id}",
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

/// Builds a minimal, valid single-page PDF with computed xref offsets.
fn minimal_single_page_pdf() -> Vec<u8> {
    let content = "0 0 1 rg 20 20 100 100 re f\n";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] \
         /Resources << >> /Contents 4 0 R >>"
            .to_string(),
        format!(
            "<< /Length {} >>\nstream\n{}endstream",
            content.len(),
            content
        ),
    ];

    let mut pdf = String::from("%PDF-1.4\n");
    let mut offsets = Vec::with_capacity(objects.len());
    for (index, body) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.push_str(&format!("{} 0 obj\n{}\nendobj\n", index + 1, body));
    }

    let xref_offset = pdf.len();
    pdf.push_str(&format!("xref\n0 {}\n", objects.len() + 1));
    pdf.push_str("0000000000 65535 f \n");
    for offset in offsets {
        pdf.push_str(&format!("{offset:010} 00000 n \n"));
    }
    pdf.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
        objects.len() + 1
    ));

    pdf.into_bytes()
}

fn write_sample_pdf(dir: &Path) -> PathBuf {
    let path = dir.join("sample.pdf");
    fs::write(&path, minimal_single_page_pdf()).expect("write sample pdf");
    path
}

fn png_dimensions(bytes: &[u8]) -> (u32, u32) {
    assert!(bytes.len() >= 24, "PNG should include an IHDR chunk");
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    (width, height)
}

#[test]
fn page_count_reads_single_page_pdf() {
    let temp = TempDir::new("page-count");
    let pdf = write_sample_pdf(&temp.path);
    assert_eq!(page_count(&pdf).expect("page count"), 1);
}

#[test]
fn render_page_creates_png_and_reuses_cache() {
    let temp = TempDir::new("render");
    let pdf = write_sample_pdf(&temp.path);
    let cache = temp.path.join("cache");
    let renderer = PdfRenderer::new(&cache);

    let first = renderer.render_page(&pdf, 1, 100).expect("render page");
    assert!(first.is_file(), "rendered PNG should exist");
    assert_eq!(first.parent(), Some(cache.as_path()));
    let bytes = fs::read(&first).expect("read rendered PNG");
    assert!(bytes.len() > 8, "rendered PNG should be non-empty");
    assert_eq!(&bytes[..4], b"\x89PNG", "rendered file should be a PNG");
    assert_eq!(
        png_dimensions(&bytes),
        (277, 277),
        "200pt page at 100 DPI should render at 277x277 pixels"
    );

    let first_mtime = fs::metadata(&first)
        .expect("metadata")
        .modified()
        .expect("mtime")
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("mtime after epoch");

    let second = renderer.render_page(&pdf, 1, 100).expect("cached render");
    assert_eq!(second, first, "second call should hit the same cache entry");
    let second_mtime = fs::metadata(&second)
        .expect("metadata")
        .modified()
        .expect("mtime")
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("mtime after epoch");
    assert_eq!(
        second_mtime, first_mtime,
        "cache hit should not rewrite the PNG"
    );

    let entries: Vec<_> = fs::read_dir(&cache)
        .expect("read cache dir")
        .filter_map(|entry| entry.ok())
        .collect();
    assert_eq!(entries.len(), 1, "no temporary files should remain");
}

#[test]
fn render_page_rejects_garbage_and_invalid_pages() {
    let temp = TempDir::new("invalid");
    let pdf = write_sample_pdf(&temp.path);
    let renderer = PdfRenderer::new(temp.path.join("cache"));

    let err = renderer.render_page(&pdf, 0, 100).unwrap_err();
    assert!(matches!(err, CoreError::InvalidPath(_)));
    let err = renderer.render_page(&pdf, 2, 100).unwrap_err();
    assert!(matches!(err, CoreError::InvalidPage(2)));

    let garbage = temp.path.join("garbage.pdf");
    fs::write(&garbage, b"this is not a PDF file").expect("write garbage");
    let err = renderer.render_page(&garbage, 1, 100).unwrap_err();
    assert!(
        matches!(err, CoreError::Parse(_) | CoreError::PdfToolMissing(_)),
        "unexpected error: {err}"
    );
}
