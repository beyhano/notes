//! High-fidelity visual preview and PDF export for Office documents.
//!
//! Each Office format is rendered in-process by a bundled pure-Rust engine:
//! DOCX via WordCraft, XLSX via GridCraft (active sheet to PDF), and PPTX via
//! DeckCraft (all slides to PDF). No external tools are invoked.
//!
//! Cache keys cover the canonical source path, its modification time, its size,
//! and a renderer/format tag, so changes to the source trigger a fresh
//! conversion while repeated previews hit the cache.
//!
//! Conversions are bounded and never panic. Failures are reported as
//! [`CoreError::Parse`] so callers can silently fall back to structural
//! previews and exports.

use std::ffi::OsStr;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::UNIX_EPOCH;

use serde_json::json;

use crate::error::{CoreError, Result};

const WORDCRAFT_CACHE_KEY_TAG: &[u8] = b"notes-office-pdf-v2-wordcraft";
const GRIDCRAFT_CACHE_KEY_TAG: &[u8] = b"notes-office-pdf-v3-gridcraft";
const DECKCRAFT_CACHE_KEY_TAG: &[u8] = b"notes-office-pdf-v4-deckcraft";
const MAX_REASON_CHARS: usize = 500;
const MAX_ERROR_PATH_CHARS: usize = 200;

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OfficeFormat {
    Docx,
    Xlsx,
    Pptx,
}

impl OfficeFormat {
    fn from_path(path: &Path) -> Option<Self> {
        let extension = path.extension().and_then(|extension| extension.to_str())?;
        if extension.eq_ignore_ascii_case("docx") {
            Some(Self::Docx)
        } else if extension.eq_ignore_ascii_case("xlsx") {
            Some(Self::Xlsx)
        } else if extension.eq_ignore_ascii_case("pptx") {
            Some(Self::Pptx)
        } else {
            None
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Docx => "docx",
            Self::Xlsx => "xlsx",
            Self::Pptx => "pptx",
        }
    }
}

/// Converts a DOCX, XLSX, or PPTX source file to a cached PDF.
///
/// DOCX files are rendered by the bundled pure-Rust WordCraft engine, XLSX
/// files by the bundled pure-Rust GridCraft engine (active sheet to PDF), and
/// PPTX files by the bundled pure-Rust DeckCraft engine (slides to PDF). No
/// external tool is required and LibreOffice is never invoked.
///
/// Returns the absolute path of a cached PDF that starts with `%PDF-`. A valid
/// cached conversion is returned without re-rendering. Returns
/// [`CoreError::InvalidPath`] for unsupported extensions and
/// [`CoreError::Parse`] when the engine cannot open or render the source or
/// produces no valid PDF; callers fall back to the structural preview/export.
pub fn convert_office_to_pdf(source: &Path, cache_root: &Path) -> Result<PathBuf> {
    match OfficeFormat::from_path(source) {
        Some(OfficeFormat::Docx) => convert_docx_to_pdf_with_wordcraft(source, cache_root),
        Some(OfficeFormat::Xlsx) => convert_xlsx_to_pdf_with_gridcraft(source, cache_root),
        Some(OfficeFormat::Pptx) => convert_pptx_to_pdf_with_deckcraft(source, cache_root),
        None => Err(CoreError::InvalidPath(format!(
            "visual Office preview supports only .docx, .xlsx, and .pptx files: {}",
            bounded_path(source)
        ))),
    }
}

/// Converts a DOCX source file to a cached PDF using the bundled pure-Rust
/// WordCraft engine.
///
/// Returns the absolute path of a cached PDF that starts with `%PDF-`. A valid
/// cached conversion is returned without re-rendering. Returns
/// [`CoreError::Parse`] when WordCraft cannot open or render the document or
/// produces no valid PDF.
pub fn convert_docx_to_pdf_with_wordcraft(source: &Path, cache_root: &Path) -> Result<PathBuf> {
    validate_single_extension(source, OfficeFormat::Docx, "WordCraft")?;
    let prepared = prepare_source(source, "WordCraft")?;
    let key = wordcraft_cache_key(&prepared.path, prepared.modified_nanos, prepared.size);
    let final_path = cache_root.join(format!("{key}.pdf"));
    if cached_or_prepare(cache_root, &final_path)? {
        return Ok(final_path);
    }

    let document = wordcraft_engine::io::open_path(&prepared.path)
        .map_err(|reason| engine_open_error("WordCraft", "DOCX", &prepared.path, &reason))?;
    let options = wordcraft_engine::io::ExportOptions::default();
    let pdf = wordcraft_engine::io::save_bytes_opts("preview.pdf", &document, &options)
        .map_err(|reason| engine_render_error("WordCraft", "DOCX", &prepared.path, &reason))?;
    validate_pdf_bytes(&pdf, "WordCraft", &prepared.path)?;
    install_cached_pdf_bytes(cache_root, &pdf, &final_path)?;
    Ok(final_path)
}

/// Converts an XLSX source file to a cached PDF using the bundled pure-Rust
/// GridCraft engine.
///
/// GridCraft opens the workbook, recalculates and lays out the active sheet,
/// and writes the resulting PDF to a unique temporary file under `cache_root`
/// before the bytes are validated and installed atomically.
///
/// Returns the absolute path of a cached PDF that starts with `%PDF-`. A valid
/// cached conversion is returned without re-rendering. Returns
/// [`CoreError::Parse`] when GridCraft cannot open or render the workbook or
/// produces no valid PDF.
pub fn convert_xlsx_to_pdf_with_gridcraft(source: &Path, cache_root: &Path) -> Result<PathBuf> {
    validate_single_extension(source, OfficeFormat::Xlsx, "GridCraft")?;
    let prepared = prepare_source(source, "GridCraft")?;
    let key = gridcraft_cache_key(&prepared.path, prepared.modified_nanos, prepared.size);
    let final_path = cache_root.join(format!("{key}.pdf"));
    if cached_or_prepare(cache_root, &final_path)? {
        return Ok(final_path);
    }

    let source_path = engine_path(&prepared.path, "GridCraft")?;
    let output = TempPdfOutput::create(cache_root, "gridcraft")?;
    let output_path = engine_path(&output.path, "GridCraft")?;
    let mut session = gridcraft_engine::Session::new();
    session
        .execute("file.open", json!({ "path": source_path }))
        .map_err(|err| engine_open_error("GridCraft", "XLSX", &prepared.path, &err))?;
    session
        .execute("file.exportPdf", json!({ "path": output_path }))
        .map_err(|err| engine_render_error("GridCraft", "XLSX", &prepared.path, &err))?;
    let pdf = read_exported_pdf(&output.path, "GridCraft", &prepared.path)?;
    install_cached_pdf_bytes(cache_root, &pdf, &final_path)?;
    Ok(final_path)
}

/// Converts a PPTX source file to a cached PDF using the bundled pure-Rust
/// DeckCraft engine.
///
/// DeckCraft opens the presentation and exports all slides as a PDF to a unique
/// temporary file under `cache_root` before the bytes are validated and
/// installed atomically.
///
/// Returns the absolute path of a cached PDF that starts with `%PDF-`. A valid
/// cached conversion is returned without re-rendering. Returns
/// [`CoreError::Parse`] when DeckCraft cannot open or render the presentation
/// or produces no valid PDF.
pub fn convert_pptx_to_pdf_with_deckcraft(source: &Path, cache_root: &Path) -> Result<PathBuf> {
    validate_single_extension(source, OfficeFormat::Pptx, "DeckCraft")?;
    let prepared = prepare_source(source, "DeckCraft")?;
    let key = deckcraft_cache_key(&prepared.path, prepared.modified_nanos, prepared.size);
    let final_path = cache_root.join(format!("{key}.pdf"));
    if cached_or_prepare(cache_root, &final_path)? {
        return Ok(final_path);
    }

    let source_path = engine_path(&prepared.path, "DeckCraft")?;
    let output = TempPdfOutput::create(cache_root, "deckcraft")?;
    let output_path = engine_path(&output.path, "DeckCraft")?;
    let mut session = deckcraft_engine::Session::new();
    session
        .execute("file.open", &json!({ "path": source_path }))
        .map_err(|err| engine_open_error("DeckCraft", "PPTX", &prepared.path, &err))?;
    session
        .execute("file.export", &json!({ "path": output_path }))
        .map_err(|err| engine_render_error("DeckCraft", "PPTX", &prepared.path, &err))?;
    let pdf = read_exported_pdf(&output.path, "DeckCraft", &prepared.path)?;
    install_cached_pdf_bytes(cache_root, &pdf, &final_path)?;
    Ok(final_path)
}

fn validate_single_extension(source: &Path, kind: OfficeFormat, engine: &str) -> Result<()> {
    if OfficeFormat::from_path(source) == Some(kind) {
        Ok(())
    } else {
        Err(CoreError::InvalidPath(format!(
            "{engine} visual preview supports only .{} files: {}",
            kind.extension(),
            bounded_path(source)
        )))
    }
}

struct PreparedSource {
    path: PathBuf,
    modified_nanos: u128,
    size: u64,
}

fn prepare_source(source: &Path, engine: &str) -> Result<PreparedSource> {
    let path = fs::canonicalize(source).map_err(|err| CoreError::from_io(source, err))?;
    let metadata = fs::metadata(&path).map_err(|err| CoreError::from_io(&path, err))?;
    if !metadata.is_file() {
        return Err(CoreError::NotFound(path.display().to_string()));
    }
    if !has_zip_magic(&path) {
        return Err(CoreError::Parse(format!(
            "{engine} cannot open {}: not a valid Office document archive",
            bounded_path(&path)
        )));
    }
    Ok(PreparedSource {
        path,
        modified_nanos: modified_nanos(&metadata),
        size: metadata.len(),
    })
}

fn cached_or_prepare(cache_root: &Path, final_path: &Path) -> Result<bool> {
    if is_valid_pdf(final_path) {
        return Ok(true);
    }
    fs::create_dir_all(cache_root).map_err(|err| CoreError::from_io(cache_root, err))?;
    Ok(false)
}

fn engine_path(path: &Path, engine: &str) -> Result<String> {
    path.to_str().map(str::to_owned).ok_or_else(|| {
        CoreError::InvalidPath(format!(
            "{engine} requires a UTF-8 path: {}",
            bounded_path(path)
        ))
    })
}

fn engine_open_error(
    engine: &str,
    format: &str,
    source: &Path,
    error: &impl std::fmt::Display,
) -> CoreError {
    CoreError::Parse(format!(
        "{engine} could not open {format} {}: {}",
        bounded_path(source),
        bounded_reason(&error.to_string())
    ))
}

fn engine_render_error(
    engine: &str,
    format: &str,
    source: &Path,
    error: &impl std::fmt::Display,
) -> CoreError {
    CoreError::Parse(format!(
        "{engine} could not render {format} {} to PDF: {}",
        bounded_path(source),
        bounded_reason(&error.to_string())
    ))
}

fn read_exported_pdf(path: &Path, engine: &str, source: &Path) -> Result<Vec<u8>> {
    let bytes = fs::read(path).map_err(|err| {
        CoreError::Parse(format!(
            "{engine} produced no readable PDF for {}: {}",
            bounded_path(source),
            bounded_reason(&err.to_string())
        ))
    })?;
    validate_pdf_bytes(&bytes, engine, source)?;
    Ok(bytes)
}

fn validate_pdf_bytes(bytes: &[u8], engine: &str, source: &Path) -> Result<()> {
    if bytes.len() < 5 || &bytes[..5] != b"%PDF-" {
        return Err(CoreError::Parse(format!(
            "{engine} produced no valid PDF for {}",
            bounded_path(source)
        )));
    }
    Ok(())
}

struct TempPdfOutput {
    dir: PathBuf,
    path: PathBuf,
}

impl TempPdfOutput {
    fn create(cache_root: &Path, label: &str) -> Result<Self> {
        let dir = cache_root.join(format!(".tmp-{label}-{}", unique_suffix()));
        if let Err(err) = fs::create_dir_all(&dir) {
            let _ = fs::remove_dir_all(&dir);
            return Err(CoreError::from_io(&dir, err));
        }
        let path = dir.join("output.pdf");
        Ok(Self { dir, path })
    }
}

impl Drop for TempPdfOutput {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn modified_nanos(metadata: &fs::Metadata) -> u128 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
}

fn wordcraft_cache_key(path: &Path, modified_nanos: u128, size: u64) -> String {
    cache_key_with_tag(WORDCRAFT_CACHE_KEY_TAG, path, modified_nanos, size)
}

fn gridcraft_cache_key(path: &Path, modified_nanos: u128, size: u64) -> String {
    cache_key_with_tag(GRIDCRAFT_CACHE_KEY_TAG, path, modified_nanos, size)
}

fn deckcraft_cache_key(path: &Path, modified_nanos: u128, size: u64) -> String {
    cache_key_with_tag(DECKCRAFT_CACHE_KEY_TAG, path, modified_nanos, size)
}

fn cache_key_with_tag(tag: &[u8], path: &Path, modified_nanos: u128, size: u64) -> String {
    let mut hash = FNV_OFFSET_BASIS;
    fnv1a_bytes(&mut hash, tag);
    fnv1a_bytes(&mut hash, &[0]);
    hash_os_str(&mut hash, path.as_os_str());
    fnv1a_bytes(&mut hash, &[0]);
    fnv1a_bytes(&mut hash, &modified_nanos.to_le_bytes());
    fnv1a_bytes(&mut hash, &size.to_le_bytes());
    format!("{hash:016x}")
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

fn has_zip_magic(path: &Path) -> bool {
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 2];
    file.read_exact(&mut magic).is_ok() && &magic == b"PK"
}

fn is_valid_pdf(path: &Path) -> bool {
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let Ok(metadata) = file.metadata() else {
        return false;
    };
    if !metadata.is_file() || metadata.len() < 5 {
        return false;
    }
    let mut header = [0u8; 5];
    file.read_exact(&mut header).is_ok() && &header == b"%PDF-"
}

fn bounded_reason(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return "(no detail)".to_string();
    }
    let count = trimmed.chars().count();
    if count <= MAX_REASON_CHARS {
        return trimmed.to_string();
    }
    format!(
        "…{}",
        trimmed
            .chars()
            .skip(count - MAX_REASON_CHARS)
            .collect::<String>()
    )
}

fn bounded_path(path: &Path) -> String {
    let text = path.display().to_string();
    let count = text.chars().count();
    if count <= MAX_ERROR_PATH_CHARS {
        return text;
    }
    format!(
        "…{}",
        text.chars()
            .skip(count - MAX_ERROR_PATH_CHARS)
            .collect::<String>()
    )
}

fn unique_suffix() -> String {
    let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{}-{id}", std::process::id())
}

fn install_cached_pdf_bytes(cache_root: &Path, bytes: &[u8], final_path: &Path) -> Result<()> {
    let temp_path = cache_root.join(format!(".tmp-office-{}.pdf", unique_suffix()));
    if let Err(err) = fs::write(&temp_path, bytes) {
        let _ = fs::remove_file(&temp_path);
        return Err(CoreError::Io(err));
    }
    finish_cached_pdf_install(&temp_path, final_path)
}

fn finish_cached_pdf_install(temp_path: &Path, final_path: &Path) -> Result<()> {
    if fs::rename(temp_path, final_path).is_ok() {
        return Ok(());
    }
    if is_valid_pdf(final_path) {
        let _ = fs::remove_file(temp_path);
        return Ok(());
    }
    // Some platforms refuse to rename over an existing file.
    let _ = fs::remove_file(final_path);
    match fs::rename(temp_path, final_path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(temp_path);
            Err(CoreError::Io(err))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "notes-core-office-preview-{name}-{}",
                unique_suffix()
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
    fn cache_keys_are_tagged_and_sensitive_to_all_inputs() {
        let wordcraft = wordcraft_cache_key(Path::new("/tmp/doc.docx"), 42, 100);
        let gridcraft = gridcraft_cache_key(Path::new("/tmp/book.xlsx"), 42, 100);
        let deckcraft = deckcraft_cache_key(Path::new("/tmp/deck.pptx"), 42, 100);
        for key in [&wordcraft, &gridcraft, &deckcraft] {
            assert_eq!(key.len(), 16);
            assert!(key.chars().all(|ch| ch.is_ascii_hexdigit()));
        }
        assert_eq!(
            wordcraft,
            wordcraft_cache_key(Path::new("/tmp/doc.docx"), 42, 100)
        );
        assert_eq!(
            gridcraft,
            gridcraft_cache_key(Path::new("/tmp/book.xlsx"), 42, 100)
        );
        assert_eq!(
            deckcraft,
            deckcraft_cache_key(Path::new("/tmp/deck.pptx"), 42, 100)
        );
        assert_ne!(wordcraft, gridcraft);
        assert_ne!(wordcraft, deckcraft);
        assert_ne!(gridcraft, deckcraft);

        assert_ne!(
            wordcraft,
            wordcraft_cache_key(Path::new("/tmp/other.docx"), 42, 100)
        );
        assert_ne!(
            wordcraft,
            wordcraft_cache_key(Path::new("/tmp/doc.docx"), 43, 100)
        );
        assert_ne!(
            wordcraft,
            wordcraft_cache_key(Path::new("/tmp/doc.docx"), 42, 101)
        );
        assert_ne!(
            gridcraft,
            gridcraft_cache_key(Path::new("/tmp/other.xlsx"), 42, 100)
        );
        assert_ne!(
            gridcraft,
            gridcraft_cache_key(Path::new("/tmp/book.xlsx"), 43, 100)
        );
        assert_ne!(
            gridcraft,
            gridcraft_cache_key(Path::new("/tmp/book.xlsx"), 42, 101)
        );
        assert_ne!(
            deckcraft,
            deckcraft_cache_key(Path::new("/tmp/other.pptx"), 42, 100)
        );
        assert_ne!(
            deckcraft,
            deckcraft_cache_key(Path::new("/tmp/deck.pptx"), 43, 100)
        );
        assert_ne!(
            deckcraft,
            deckcraft_cache_key(Path::new("/tmp/deck.pptx"), 42, 101)
        );
    }

    #[test]
    fn bounded_reason_keeps_tail_and_bounds_length() {
        let long = format!("{}END", "x".repeat(MAX_REASON_CHARS + 20));
        let snippet = bounded_reason(&long);
        assert_eq!(snippet.chars().count(), MAX_REASON_CHARS + 1);
        assert!(snippet.starts_with('…'));
        assert!(snippet.ends_with("END"));
        assert_eq!(bounded_reason("   "), "(no detail)");
    }

    #[test]
    fn rejects_unsupported_extensions_and_missing_sources() {
        let temp = TempDir::new("reject");
        let text = temp.path.join("note.txt");
        fs::write(&text, b"hello").expect("write text");
        let err = convert_office_to_pdf(&text, &temp.path.join("cache")).unwrap_err();
        assert!(matches!(err, CoreError::InvalidPath(_)));

        let missing = temp.path.join("missing.docx");
        let err = convert_office_to_pdf(&missing, &temp.path.join("cache")).unwrap_err();
        assert!(matches!(err, CoreError::NotFound(_)));
    }

    #[test]
    fn renderer_helpers_reject_other_extensions() {
        let temp = TempDir::new("wrong-ext");
        let source = temp.path.join("sample.docx");
        fs::write(&source, b"PK\x03\x04placeholder").expect("write placeholder");
        let cache = temp.path.join("cache");

        let err = convert_xlsx_to_pdf_with_gridcraft(&source, &cache).unwrap_err();
        assert!(matches!(err, CoreError::InvalidPath(_)));
        let err = convert_pptx_to_pdf_with_deckcraft(&source, &cache).unwrap_err();
        assert!(matches!(err, CoreError::InvalidPath(_)));
    }
}
