//! Optional high-fidelity visual preview for Office documents.
//!
//! DOCX files are rendered first by the bundled pure-Rust WordCraft engine, so
//! DOCX visual previews work without any external tool. When WordCraft cannot
//! render a file, DOCX falls back to LibreOffice; XLSX and PPTX use LibreOffice
//! only. When LibreOffice (`soffice` or `libreoffice`) is installed, files are
//! converted headlessly to PDF in a unique temporary profile and the resulting
//! PDF is cached under the supplied cache root.
//!
//! Cache keys cover the canonical source path, its modification time, its size,
//! and a renderer/format tag, so changes to the source trigger a fresh
//! conversion while repeated previews hit the cache.
//!
//! LibreOffice conversion runs a bounded subprocess (60 second timeout, no
//! shell) and never panics. Missing tools are reported as
//! [`CoreError::OfficeToolMissing`] so callers can silently fall back to
//! structural previews.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, UNIX_EPOCH};

use crate::error::{CoreError, Result};

const TOOL_CANDIDATES: [&str; 2] = ["soffice", "libreoffice"];
const CACHE_KEY_TAG: &[u8] = b"notes-office-pdf-v1";
const WORDCRAFT_CACHE_KEY_TAG: &[u8] = b"notes-office-pdf-v2-wordcraft";
const CONVERSION_TIMEOUT_SECS: u64 = 60;
const POLL_INTERVAL_MS: u64 = 50;
const MAX_LOG_CHARS: usize = 500;
const MAX_LOG_READ_BYTES: u64 = 8192;
const MAX_ERROR_PATH_CHARS: usize = 200;

const FNV_OFFSET_BASIS: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Converts a DOCX, XLSX, or PPTX source file to a cached PDF.
///
/// DOCX files are rendered first with the bundled pure-Rust WordCraft engine
/// (no LibreOffice required), falling back to a system LibreOffice executable
/// (`soffice`, then `libreoffice`) when WordCraft cannot render the file. XLSX
/// and PPTX files use LibreOffice only.
///
/// Returns the absolute path of a cached PDF that starts with `%PDF-`. A valid
/// cached conversion is returned without re-rendering. Returns
/// [`CoreError::OfficeToolMissing`] when a required LibreOffice executable is
/// missing, and [`CoreError::Parse`] when conversion fails, times out, or
/// produces no valid PDF.
pub fn convert_office_to_pdf(source: &Path, cache_root: &Path) -> Result<PathBuf> {
    if is_docx_source(source) {
        return match convert_docx_to_pdf_with_wordcraft(source, cache_root) {
            Ok(path) => Ok(path),
            Err(wordcraft_error) => match convert_inner(source, cache_root, None) {
                Ok(path) => Ok(path),
                Err(libreoffice_error) => Err(combine_conversion_errors(
                    wordcraft_error,
                    libreoffice_error,
                )),
            },
        };
    }
    convert_inner(source, cache_root, None)
}

/// Converts a DOCX source file to a cached PDF using the bundled pure-Rust
/// WordCraft engine, without invoking LibreOffice.
///
/// Returns the absolute path of a cached PDF that starts with `%PDF-`. A valid
/// cached conversion is returned without re-rendering. Returns
/// [`CoreError::Parse`] when WordCraft cannot open or render the document or
/// produces no valid PDF.
pub fn convert_docx_to_pdf_with_wordcraft(source: &Path, cache_root: &Path) -> Result<PathBuf> {
    validate_docx_extension(source)?;

    let source = fs::canonicalize(source).map_err(|err| CoreError::from_io(source, err))?;
    let metadata = fs::metadata(&source).map_err(|err| CoreError::from_io(&source, err))?;
    if !metadata.is_file() {
        return Err(CoreError::NotFound(source.display().to_string()));
    }
    if !has_zip_magic(&source) {
        return Err(CoreError::Parse(format!(
            "not a valid Office document archive: {}",
            bounded_path(&source)
        )));
    }
    let modified_nanos = modified_nanos(&metadata);
    let key = wordcraft_cache_key(&source, modified_nanos, metadata.len());
    let final_path = cache_root.join(format!("{key}.pdf"));
    if is_valid_pdf(&final_path) {
        return Ok(final_path);
    }

    fs::create_dir_all(cache_root).map_err(|err| CoreError::from_io(cache_root, err))?;

    let document = wordcraft_engine::io::open_path(&source).map_err(|reason| {
        CoreError::Parse(format!(
            "WordCraft could not open DOCX {}: {}",
            bounded_path(&source),
            bounded_reason(&reason)
        ))
    })?;
    let options = wordcraft_engine::io::ExportOptions::default();
    let pdf = wordcraft_engine::io::save_bytes_opts("preview.pdf", &document, &options).map_err(
        |reason| {
            CoreError::Parse(format!(
                "WordCraft could not render DOCX {} to PDF: {}",
                bounded_path(&source),
                bounded_reason(&reason)
            ))
        },
    )?;
    if pdf.len() < 5 || &pdf[..5] != b"%PDF-" {
        return Err(CoreError::Parse(format!(
            "WordCraft produced no valid PDF for {}",
            bounded_path(&source)
        )));
    }
    install_cached_pdf_bytes(cache_root, &pdf, &final_path)?;
    Ok(final_path)
}

/// Like [`convert_office_to_pdf`], but uses an explicit LibreOffice converter
/// executable instead of searching for `soffice`/`libreoffice`.
///
/// This always exercises the LibreOffice conversion path (WordCraft is not
/// attempted). Intended for tests and diagnostics that need to exercise
/// missing-tool or custom-tool behavior without altering the user's installed
/// tools.
pub fn convert_office_to_pdf_with_tool(
    source: &Path,
    cache_root: &Path,
    tool: impl AsRef<OsStr>,
) -> Result<PathBuf> {
    convert_inner(source, cache_root, Some(tool.as_ref()))
}

/// Returns `true` when a LibreOffice executable responding to `--version` is
/// available on `PATH`.
pub fn office_visual_preview_available() -> bool {
    TOOL_CANDIDATES.iter().any(|tool| {
        Command::new(tool)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    })
}

fn convert_inner(
    source: &Path,
    cache_root: &Path,
    explicit_tool: Option<&OsStr>,
) -> Result<PathBuf> {
    validate_office_extension(source)?;

    let source = fs::canonicalize(source).map_err(|err| CoreError::from_io(source, err))?;
    let metadata = fs::metadata(&source).map_err(|err| CoreError::from_io(&source, err))?;
    if !metadata.is_file() {
        return Err(CoreError::NotFound(source.display().to_string()));
    }
    if !has_zip_magic(&source) {
        return Err(CoreError::Parse(format!(
            "not a valid Office document archive: {}",
            bounded_path(&source)
        )));
    }
    let modified_nanos = modified_nanos(&metadata);
    let key = office_cache_key(&source, modified_nanos, metadata.len());
    let final_path = cache_root.join(format!("{key}.pdf"));
    if is_valid_pdf(&final_path) {
        return Ok(final_path);
    }

    fs::create_dir_all(cache_root).map_err(|err| CoreError::from_io(cache_root, err))?;

    let candidates: Vec<OsString> = match explicit_tool {
        Some(tool) => vec![tool.to_os_string()],
        None => TOOL_CANDIDATES
            .iter()
            .copied()
            .map(OsString::from)
            .collect(),
    };

    for candidate in candidates {
        let scratch = ConversionScratch::create(cache_root)?;
        match run_conversion(&candidate, &scratch, &source) {
            Ok(()) => {
                let produced = find_produced_pdf(&scratch.out_dir, &source).ok_or_else(|| {
                    CoreError::Parse(format!(
                        "LibreOffice produced no readable PDF for {}",
                        bounded_path(&source)
                    ))
                })?;
                install_cached_pdf(cache_root, &produced, &final_path)?;
                return Ok(final_path);
            }
            Err(AttemptError::ToolNotFound) => {
                if explicit_tool.is_some() {
                    return Err(CoreError::OfficeToolMissing(
                        candidate.to_string_lossy().into_owned(),
                    ));
                }
            }
            Err(AttemptError::Failure(error)) => return Err(error),
        }
    }

    Err(CoreError::OfficeToolMissing(TOOL_CANDIDATES[0].to_string()))
}

fn validate_office_extension(source: &Path) -> Result<()> {
    let extension = source
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    match extension.as_deref() {
        Some("docx" | "xlsx" | "pptx") => Ok(()),
        _ => Err(CoreError::InvalidPath(format!(
            "visual Office preview supports only .docx, .xlsx, and .pptx files: {}",
            bounded_path(source)
        ))),
    }
}

fn validate_docx_extension(source: &Path) -> Result<()> {
    if is_docx_source(source) {
        Ok(())
    } else {
        Err(CoreError::InvalidPath(format!(
            "WordCraft visual preview supports only .docx files: {}",
            bounded_path(source)
        )))
    }
}

fn is_docx_source(source: &Path) -> bool {
    source
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("docx"))
}

fn modified_nanos(metadata: &fs::Metadata) -> u128 {
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
}

fn office_cache_key(path: &Path, modified_nanos: u128, size: u64) -> String {
    cache_key_with_tag(CACHE_KEY_TAG, path, modified_nanos, size)
}

fn wordcraft_cache_key(path: &Path, modified_nanos: u128, size: u64) -> String {
    cache_key_with_tag(WORDCRAFT_CACHE_KEY_TAG, path, modified_nanos, size)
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

fn combine_conversion_errors(
    wordcraft_error: CoreError,
    libreoffice_error: CoreError,
) -> CoreError {
    if matches!(
        libreoffice_error,
        CoreError::NotFound(_) | CoreError::InvalidPath(_)
    ) {
        return libreoffice_error;
    }
    CoreError::Parse(format!(
        "DOCX visual preview failed (WordCraft: {}; LibreOffice: {})",
        bounded_reason(&wordcraft_error.to_string()),
        bounded_reason(&libreoffice_error.to_string())
    ))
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
    if count <= MAX_LOG_CHARS {
        return trimmed.to_string();
    }
    format!(
        "…{}",
        trimmed
            .chars()
            .skip(count - MAX_LOG_CHARS)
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

fn file_url(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let normalized = if raw.starts_with('/') {
        raw
    } else {
        format!("/{raw}")
    };
    let mut out = String::from("file://");
    for byte in normalized.as_bytes() {
        let byte = *byte;
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(hex_digit(byte >> 4));
            out.push(hex_digit(byte & 0x0f));
        }
    }
    out
}

fn hex_digit(value: u8) -> char {
    char::from(if value < 10 {
        b'0' + value
    } else {
        b'A' + (value - 10)
    })
}

fn unique_suffix() -> String {
    let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{}-{id}", std::process::id())
}

struct ConversionScratch {
    base: PathBuf,
    profile_dir: PathBuf,
    out_dir: PathBuf,
    stdout_path: PathBuf,
    stderr_path: PathBuf,
}

impl ConversionScratch {
    fn create(cache_root: &Path) -> Result<Self> {
        let base = cache_root.join(format!("tmp-office-{}", unique_suffix()));
        let profile_dir = base.join("profile");
        let out_dir = base.join("out");
        let stdout_path = base.join("stdout.log");
        let stderr_path = base.join("stderr.log");
        let result = (|| -> Result<()> {
            fs::create_dir_all(&profile_dir)
                .map_err(|err| CoreError::from_io(&profile_dir, err))?;
            fs::create_dir_all(&out_dir).map_err(|err| CoreError::from_io(&out_dir, err))?;
            Ok(())
        })();
        if let Err(error) = result {
            let _ = fs::remove_dir_all(&base);
            return Err(error);
        }
        Ok(Self {
            base,
            profile_dir,
            out_dir,
            stdout_path,
            stderr_path,
        })
    }
}

impl Drop for ConversionScratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

enum AttemptError {
    ToolNotFound,
    Failure(CoreError),
}

fn run_conversion(
    tool: &OsStr,
    scratch: &ConversionScratch,
    source: &Path,
) -> std::result::Result<(), AttemptError> {
    let stdout = fs::File::create(&scratch.stdout_path)
        .map_err(|err| AttemptError::Failure(CoreError::Io(err)))?;
    let stderr = fs::File::create(&scratch.stderr_path)
        .map_err(|err| AttemptError::Failure(CoreError::Io(err)))?;

    let args: Vec<OsString> = vec![
        OsString::from(format!(
            "-env:UserInstallation={}",
            file_url(&scratch.profile_dir)
        )),
        OsString::from("--headless"),
        OsString::from("--convert-to"),
        OsString::from("pdf"),
        OsString::from("--outdir"),
        scratch.out_dir.as_os_str().to_os_string(),
        source.as_os_str().to_os_string(),
    ];

    let mut child = Command::new(tool)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout))
        .stderr(Stdio::from(stderr))
        .spawn()
        .map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                AttemptError::ToolNotFound
            } else {
                AttemptError::Failure(CoreError::Io(err))
            }
        })?;

    let deadline = Instant::now() + Duration::from_secs(CONVERSION_TIMEOUT_SECS);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let stderr = read_bounded_log(&scratch.stderr_path);
                    return Err(AttemptError::Failure(CoreError::Parse(format!(
                        "LibreOffice conversion timed out after {CONVERSION_TIMEOUT_SECS}s for {}: {}",
                        bounded_path(source),
                        stderr
                    ))));
                }
                std::thread::sleep(Duration::from_millis(POLL_INTERVAL_MS));
            }
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(AttemptError::Failure(CoreError::Io(err)));
            }
        }
    };

    if !status.success() {
        let stderr = read_bounded_log(&scratch.stderr_path);
        return Err(AttemptError::Failure(CoreError::Parse(format!(
            "LibreOffice conversion failed ({status}) for {}: {}",
            bounded_path(source),
            stderr
        ))));
    }
    Ok(())
}

fn read_bounded_log(path: &Path) -> String {
    let Ok(file) = fs::File::open(path) else {
        return String::new();
    };
    let mut limited = file.take(MAX_LOG_READ_BYTES);
    let mut buffer = Vec::new();
    if limited.read_to_end(&mut buffer).is_err() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&buffer);
    let trimmed = text.trim();
    let count = trimmed.chars().count();
    let snippet: String = if count > MAX_LOG_CHARS {
        trimmed.chars().skip(count - MAX_LOG_CHARS).collect()
    } else {
        trimmed.to_string()
    };
    if snippet.is_empty() {
        "(no output)".to_string()
    } else {
        snippet
    }
}

fn find_produced_pdf(out_dir: &Path, source: &Path) -> Option<PathBuf> {
    if let Some(stem) = source.file_stem() {
        let expected = out_dir.join(format!("{}.pdf", stem.to_string_lossy()));
        if is_valid_pdf(&expected) {
            return Some(expected);
        }
    }
    let entries = fs::read_dir(out_dir).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        let is_pdf = path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"));
        if is_pdf && is_valid_pdf(&path) {
            return Some(path);
        }
    }
    None
}

fn install_cached_pdf(cache_root: &Path, produced: &Path, final_path: &Path) -> Result<()> {
    let temp_path = cache_root.join(format!(".tmp-office-{}.pdf", unique_suffix()));
    if let Err(err) = fs::copy(produced, &temp_path) {
        let _ = fs::remove_file(&temp_path);
        return Err(CoreError::Io(err));
    }
    finish_cached_pdf_install(&temp_path, final_path)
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
    fn cache_key_is_stable_and_sensitive_to_all_inputs() {
        let base = office_cache_key(Path::new("/tmp/doc.docx"), 42, 100);
        assert_eq!(base.len(), 16);
        assert!(base.chars().all(|ch| ch.is_ascii_hexdigit()));
        assert_eq!(base, office_cache_key(Path::new("/tmp/doc.docx"), 42, 100));
        assert_ne!(
            base,
            office_cache_key(Path::new("/tmp/other.docx"), 42, 100)
        );
        assert_ne!(base, office_cache_key(Path::new("/tmp/doc.docx"), 43, 100));
        assert_ne!(base, office_cache_key(Path::new("/tmp/doc.docx"), 42, 101));
    }

    #[test]
    fn wordcraft_cache_key_is_tagged_and_sensitive_to_all_inputs() {
        let base = wordcraft_cache_key(Path::new("/tmp/doc.docx"), 42, 100);
        assert_eq!(base.len(), 16);
        assert!(base.chars().all(|ch| ch.is_ascii_hexdigit()));
        assert_eq!(
            base,
            wordcraft_cache_key(Path::new("/tmp/doc.docx"), 42, 100)
        );
        assert_ne!(base, office_cache_key(Path::new("/tmp/doc.docx"), 42, 100));
        assert_ne!(
            base,
            wordcraft_cache_key(Path::new("/tmp/other.docx"), 42, 100)
        );
        assert_ne!(
            base,
            wordcraft_cache_key(Path::new("/tmp/doc.docx"), 43, 100)
        );
        assert_ne!(
            base,
            wordcraft_cache_key(Path::new("/tmp/doc.docx"), 42, 101)
        );
    }

    #[test]
    fn file_url_encodes_spaces_and_normalizes_separators() {
        assert_eq!(
            file_url(Path::new("/tmp/office profile")),
            "file:///tmp/office%20profile"
        );
        assert_eq!(file_url(Path::new("/tmp/a-b_c.d")), "file:///tmp/a-b_c.d");
    }

    #[test]
    fn bounded_log_keeps_tail_and_bounds_length() {
        let temp = TempDir::new("log");
        let log = temp.path.join("stderr.log");
        let long = format!("{}END", "x".repeat(MAX_LOG_CHARS + 20));
        fs::write(&log, long).expect("write log");
        let snippet = read_bounded_log(&log);
        assert_eq!(snippet.chars().count(), MAX_LOG_CHARS);
        assert!(snippet.ends_with("END"));
        assert_eq!(read_bounded_log(&temp.path.join("missing")), "");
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
    fn reports_explicit_missing_tool() {
        let temp = TempDir::new("missing-tool");
        let source = temp.path.join("sample.docx");
        fs::write(&source, b"PK\x03\x04placeholder").expect("write placeholder");
        let err = convert_office_to_pdf_with_tool(
            &source,
            &temp.path.join("cache"),
            "notes-missing-soffice-binary",
        )
        .unwrap_err();
        assert!(matches!(
            err,
            CoreError::OfficeToolMissing(tool) if tool == "notes-missing-soffice-binary"
        ));
        // Scratch directories are cleaned up even when the tool is missing.
        let cache = temp.path.join("cache");
        let leftovers: Vec<_> = fs::read_dir(&cache)
            .expect("read cache dir")
            .filter_map(|entry| entry.ok())
            .collect();
        assert!(leftovers.is_empty());
    }
}
