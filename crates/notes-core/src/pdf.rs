//! PDF inspection and rasterization via the poppler command-line tools.
//!
//! `pdfinfo` reports the page count, and `pdftoppm` renders one page at a time
//! to PNG. Rendered pages are cached on disk, keyed by the absolute PDF path,
//! its modification time, the 1-based page number, and the clamped DPI.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use crate::error::{CoreError, Result};

/// Smallest DPI accepted by [`PdfRenderer::render_page`].
pub const MIN_DPI: u32 = 50;
/// Largest DPI accepted by [`PdfRenderer::render_page`].
pub const MAX_DPI: u32 = 600;
/// Default rasterization DPI for previews.
pub const DEFAULT_DPI: u32 = 150;

const MAX_ERROR_TEXT_CHARS: usize = 300;
const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Clamps a requested DPI into the supported range.
pub fn clamp_dpi(dpi: u32) -> u32 {
    dpi.clamp(MIN_DPI, MAX_DPI)
}

/// Parses the `Pages:` line from `pdfinfo` output.
///
/// Returns `None` when the line is missing, malformed, or reports zero pages.
pub fn parse_pdfinfo_pages(output: &str) -> Option<usize> {
    for line in output.lines() {
        let line = line.trim();
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("Pages") {
            let pages = value.trim().parse::<usize>().ok()?;
            return if pages > 0 { Some(pages) } else { None };
        }
    }
    None
}

/// Returns the number of pages in a PDF by running `pdfinfo`.
pub fn page_count(pdf_path: &Path) -> Result<usize> {
    page_count_with_tool(pdf_path, OsStr::new("pdfinfo"))
}

fn page_count_with_tool(pdf_path: &Path, tool: &OsStr) -> Result<usize> {
    let abs_pdf = absolute_path(pdf_path);
    let output = Command::new(tool).arg(&abs_pdf).output().map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            CoreError::PdfToolMissing(tool.to_string_lossy().into_owned())
        } else {
            CoreError::Io(err)
        }
    })?;

    if !output.status.success() {
        return Err(CoreError::Parse(format!(
            "pdfinfo failed ({}) for {}: {}",
            output.status,
            pdf_path.display(),
            stderr_snippet(&output.stderr)
        )));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_pdfinfo_pages(&stdout).ok_or_else(|| {
        CoreError::Parse(format!(
            "pdfinfo output for {} did not contain a valid Pages count: {}",
            pdf_path.display(),
            bounded_text(&stdout)
        ))
    })
}

/// Computes a deterministic 16-character hex cache key.
///
/// The key covers the absolute PDF path, its modification time in nanoseconds
/// since the Unix epoch, the 1-based page number, and the clamped DPI.
pub fn cache_key(path: &Path, modified_nanos: u128, page: usize, dpi: u32) -> String {
    let mut hash = FNV_OFFSET_BASIS;
    hash_os_str(&mut hash, path.as_os_str());
    fnv1a_bytes(&mut hash, &[0]);
    fnv1a_bytes(&mut hash, &modified_nanos.to_le_bytes());
    fnv1a_bytes(&mut hash, &(page as u64).to_le_bytes());
    fnv1a_bytes(&mut hash, &dpi.to_le_bytes());
    format!("{hash:016x}")
}

/// Builds the argument list for `pdftoppm` after the program name.
///
/// Produces `-png -r <dpi> -f <page> -l <page> -singlefile <pdf> <prefix>`.
pub fn build_pdftoppm_args(
    pdf_path: &Path,
    page: usize,
    dpi: u32,
    output_prefix: &Path,
) -> Vec<OsString> {
    vec![
        OsString::from("-png"),
        OsString::from("-r"),
        OsString::from(dpi.to_string()),
        OsString::from("-f"),
        OsString::from(page.to_string()),
        OsString::from("-l"),
        OsString::from(page.to_string()),
        OsString::from("-singlefile"),
        pdf_path.as_os_str().to_os_string(),
        output_prefix.as_os_str().to_os_string(),
    ]
}

/// Rasterizes PDF pages with `pdftoppm` and caches the resulting PNGs.
#[derive(Debug, Clone)]
pub struct PdfRenderer {
    cache_dir: PathBuf,
    pdftoppm_tool: OsString,
}

impl PdfRenderer {
    /// Creates a renderer that stores cached PNGs under `cache_dir`.
    pub fn new(cache_dir: impl Into<PathBuf>) -> Self {
        Self {
            cache_dir: cache_dir.into(),
            pdftoppm_tool: OsString::from("pdftoppm"),
        }
    }

    /// Creates a renderer backed by the shared temporary cache directory.
    pub fn with_default_cache() -> Self {
        Self::new(std::env::temp_dir().join("notes-pdf-cache"))
    }

    /// Creates a renderer with an explicit `pdftoppm` executable name.
    #[cfg(test)]
    pub(crate) fn with_tool(
        cache_dir: impl Into<PathBuf>,
        pdftoppm_tool: impl Into<OsString>,
    ) -> Self {
        Self {
            cache_dir: cache_dir.into(),
            pdftoppm_tool: pdftoppm_tool.into(),
        }
    }

    /// Returns the directory where rendered page images are cached.
    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    /// Renders a 1-based page to a cached PNG and returns its path.
    ///
    /// The DPI is clamped to [`MIN_DPI`]..=[`MAX_DPI`]. A cached file is
    /// returned without invoking `pdftoppm`. On success the new image is moved
    /// into place atomically; on failure any temporary output is removed.
    pub fn render_page(&self, pdf_path: &Path, page: usize, dpi: u32) -> Result<PathBuf> {
        if page == 0 {
            return Err(CoreError::InvalidPath(format!(
                "PDF page numbers start at 1, got {page}"
            )));
        }

        let dpi = clamp_dpi(dpi);
        let abs_pdf = absolute_path(pdf_path);
        let metadata = fs::metadata(&abs_pdf).map_err(|err| CoreError::from_io(pdf_path, err))?;
        let modified_nanos = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);

        let key = cache_key(&abs_pdf, modified_nanos, page, dpi);
        let final_path = self.cache_dir.join(format!("{key}.png"));
        if final_path.is_file() {
            return Ok(final_path);
        }

        fs::create_dir_all(&self.cache_dir)
            .map_err(|err| CoreError::from_io(&self.cache_dir, err))?;

        let prefix = unique_temp_prefix(&self.cache_dir);
        let temp_png = prefix.with_extension("png");
        let args = build_pdftoppm_args(&abs_pdf, page, dpi, &prefix);
        let output = Command::new(&self.pdftoppm_tool)
            .args(&args)
            .output()
            .map_err(|err| {
                if err.kind() == std::io::ErrorKind::NotFound {
                    CoreError::PdfToolMissing(self.pdftoppm_tool.to_string_lossy().into_owned())
                } else {
                    CoreError::Io(err)
                }
            })?;

        if !output.status.success() {
            let _ = fs::remove_file(&temp_png);
            return Err(CoreError::Parse(format!(
                "pdftoppm failed ({}) for {} page {page} at {dpi} DPI: {}",
                output.status,
                pdf_path.display(),
                stderr_snippet(&output.stderr)
            )));
        }

        if !temp_png.is_file() {
            let _ = fs::remove_file(&temp_png);
            return Err(CoreError::Parse(format!(
                "pdftoppm produced no image for {} page {page}",
                pdf_path.display()
            )));
        }

        if let Err(err) = fs::rename(&temp_png, &final_path) {
            // Some platforms refuse to rename over an existing file.
            if final_path.is_file() {
                let _ = fs::remove_file(&final_path);
                if let Err(retry_err) = fs::rename(&temp_png, &final_path) {
                    let _ = fs::remove_file(&temp_png);
                    return Err(CoreError::Io(retry_err));
                }
            } else {
                let _ = fs::remove_file(&temp_png);
                return Err(CoreError::Io(err));
            }
        }

        Ok(final_path)
    }
}

fn unique_temp_prefix(cache_dir: &Path) -> PathBuf {
    let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    cache_dir.join(format!("tmp-{}-{id}", std::process::id()))
}

fn absolute_path(path: &Path) -> PathBuf {
    if let Ok(canonical) = fs::canonicalize(path) {
        return canonical;
    }
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

fn bounded_text(text: &str) -> String {
    let trimmed = text.trim();
    let mut out: String = trimmed.chars().take(MAX_ERROR_TEXT_CHARS).collect();
    if trimmed.chars().count() > MAX_ERROR_TEXT_CHARS {
        out.push_str("...");
    }
    out
}

fn stderr_snippet(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let bounded = bounded_text(&text);
    if bounded.is_empty() {
        "(no stderr)".to_string()
    } else {
        bounded
    }
}

fn fnv1a_bytes(hash: &mut u64, bytes: &[u8]) {
    for &byte in bytes {
        *hash ^= u64::from(byte);
        *hash = hash.wrapping_mul(FNV_PRIME);
    }
}

fn hash_os_str(hash: &mut u64, value: &OsStr) {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        fnv1a_bytes(hash, value.as_bytes());
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        for unit in value.encode_wide() {
            fnv1a_bytes(hash, &unit.to_le_bytes());
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        fnv1a_bytes(hash, value.to_string_lossy().as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(name: &str) -> Self {
            let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "notes-core-pdf-unit-{name}-{}-{id}",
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

    #[test]
    fn parses_pages_from_pdfinfo_output() {
        let sample = "Title:          demo.pdf\n\
                      Producer:       x\n\
                      Pages:          3\n\
                      Page size:      612 x 792 pts\n";
        assert_eq!(parse_pdfinfo_pages(sample), Some(3));
        assert_eq!(parse_pdfinfo_pages("Pages:1"), Some(1));
        assert_eq!(parse_pdfinfo_pages("  Pages :  42  \n"), Some(42));
        assert_eq!(
            parse_pdfinfo_pages("pages: 7\r\nEncrypted: no\r\n"),
            Some(7)
        );
    }

    #[test]
    fn rejects_missing_or_malformed_pages_line() {
        assert_eq!(parse_pdfinfo_pages("Title: no pages here\n"), None);
        assert_eq!(parse_pdfinfo_pages("Pages: many\n"), None);
        assert_eq!(parse_pdfinfo_pages("Pages:\n"), None);
        assert_eq!(parse_pdfinfo_pages("Pages: 0\n"), None);
        assert_eq!(parse_pdfinfo_pages("garbage\n\0\n"), None);
        assert_eq!(parse_pdfinfo_pages(""), None);
    }

    #[test]
    fn cache_key_is_stable_and_sensitive_to_inputs() {
        let base = cache_key(Path::new("/tmp/a.pdf"), 12_345, 1, 150);
        assert_eq!(base.len(), 16);
        assert!(base.chars().all(|ch| ch.is_ascii_hexdigit()));
        assert_eq!(base, cache_key(Path::new("/tmp/a.pdf"), 12_345, 1, 150));

        assert_ne!(base, cache_key(Path::new("/tmp/a.pdf"), 12_345, 2, 150));
        assert_ne!(base, cache_key(Path::new("/tmp/a.pdf"), 12_345, 1, 200));
        assert_ne!(base, cache_key(Path::new("/tmp/a.pdf"), 12_346, 1, 150));
        assert_ne!(base, cache_key(Path::new("/tmp/b.pdf"), 12_345, 1, 150));
    }

    #[test]
    fn clamps_dpi_to_supported_range() {
        assert_eq!(clamp_dpi(0), MIN_DPI);
        assert_eq!(clamp_dpi(49), MIN_DPI);
        assert_eq!(clamp_dpi(50), 50);
        assert_eq!(clamp_dpi(150), 150);
        assert_eq!(clamp_dpi(600), 600);
        assert_eq!(clamp_dpi(601), MAX_DPI);
        assert_eq!(clamp_dpi(u32::MAX), MAX_DPI);
    }

    #[test]
    fn builds_expected_pdftoppm_arguments() {
        let args = build_pdftoppm_args(
            Path::new("/tmp/doc.pdf"),
            2,
            150,
            Path::new("/tmp/cache/prefix"),
        );
        let expected: Vec<OsString> = [
            "-png",
            "-r",
            "150",
            "-f",
            "2",
            "-l",
            "2",
            "-singlefile",
            "/tmp/doc.pdf",
            "/tmp/cache/prefix",
        ]
        .into_iter()
        .map(OsString::from)
        .collect();
        assert_eq!(args, expected);
    }

    #[test]
    fn rejects_page_zero() {
        let temp = TempDir::new("page-zero");
        let renderer = PdfRenderer::new(&temp.path);
        let err = renderer
            .render_page(Path::new("/definitely/missing.pdf"), 0, 150)
            .unwrap_err();
        assert!(matches!(err, CoreError::InvalidPath(_)));
    }

    #[test]
    fn reports_missing_pdftoppm_tool() {
        let temp = TempDir::new("missing-pdftoppm");
        let pdf = temp.path.join("dummy.pdf");
        fs::write(&pdf, b"%PDF-1.4\n").expect("write dummy pdf");
        let renderer =
            PdfRenderer::with_tool(temp.path.join("cache"), "notes-missing-pdftoppm-binary");
        let err = renderer.render_page(&pdf, 1, 150).unwrap_err();
        assert!(matches!(
            err,
            CoreError::PdfToolMissing(tool) if tool == "notes-missing-pdftoppm-binary"
        ));
    }

    #[test]
    fn reports_missing_pdfinfo_tool() {
        let err = page_count_with_tool(
            Path::new("/tmp/whatever.pdf"),
            OsStr::new("notes-missing-pdfinfo-binary"),
        )
        .unwrap_err();
        assert!(matches!(
            err,
            CoreError::PdfToolMissing(tool) if tool == "notes-missing-pdfinfo-binary"
        ));
    }

    #[test]
    fn cache_hit_skips_tool_invocation() {
        let temp = TempDir::new("cache-hit");
        let pdf = temp.path.join("doc.pdf");
        fs::write(&pdf, b"%PDF-1.4\n").expect("write dummy pdf");
        let cache = temp.path.join("cache");
        fs::create_dir_all(&cache).expect("create cache dir");

        let abs = absolute_path(&pdf);
        let modified = fs::metadata(&abs)
            .expect("metadata")
            .modified()
            .expect("mtime")
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("mtime after epoch")
            .as_nanos();
        let key = cache_key(&abs, modified, 1, clamp_dpi(150));
        let expected = cache.join(format!("{key}.png"));
        fs::write(&expected, b"cached-png").expect("write cached png");

        let renderer = PdfRenderer::with_tool(&cache, "notes-missing-pdftoppm-binary");
        let rendered = renderer.render_page(&pdf, 1, 150).expect("cache hit");
        assert_eq!(rendered, expected);
        assert_eq!(fs::read(&rendered).expect("read png"), b"cached-png");
    }

    #[cfg(unix)]
    #[test]
    fn failing_tool_returns_parse_error_and_cleans_temp_file() {
        let temp = TempDir::new("failing-tool");
        let pdf = temp.path.join("doc.pdf");
        fs::write(&pdf, b"%PDF-1.4\n").expect("write dummy pdf");
        let cache = temp.path.join("cache");
        let renderer = PdfRenderer::with_tool(&cache, "false");
        let err = renderer.render_page(&pdf, 1, 150).unwrap_err();
        assert!(matches!(err, CoreError::Parse(_)));

        let leftovers: Vec<_> = fs::read_dir(&cache)
            .expect("read cache dir")
            .filter_map(|entry| entry.ok())
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn bounds_long_error_text() {
        let long = "x".repeat(MAX_ERROR_TEXT_CHARS + 50);
        let bounded = bounded_text(&long);
        assert_eq!(bounded.chars().count(), MAX_ERROR_TEXT_CHARS + 3);
        assert!(bounded.ends_with("..."));
        assert_eq!(bounded_text("  short  "), "short");
    }
}
