//! Error types for `notes-core`.

use std::fmt;
use std::path::Path;

/// Errors returned by core operations.
#[derive(Debug)]
pub enum CoreError {
    /// An underlying filesystem or I/O operation failed.
    Io(std::io::Error),
    /// A requested path or resource does not exist.
    NotFound(String),
    /// A path resolves outside the workspace root.
    OutsideWorkspace(String),
    /// A file could not be decoded as UTF-8 text (e.g. it contains NUL bytes).
    BinaryFile(String),
    /// A file exceeds the supported text size limit.
    TooLarge(String),
    /// A path is syntactically invalid for workspace operations.
    InvalidPath(String),
    /// A target already exists when a new entry was requested.
    AlreadyExists(String),
    /// A required external PDF tool (for example a fallback renderer or
    /// `pdfunite`) is not available.
    PdfToolMissing(String),
    /// A required external tool (such as `git`) is missing.
    GitToolMissing(String),
    /// An optional LibreOffice converter for high-fidelity visual previews of
    /// Office documents is missing.
    OfficeToolMissing(String),
    /// An optional workspace sync operation failed.
    Sync(String),
    /// A page number is outside the document's valid page range.
    InvalidPage(usize),
    /// A document could not be parsed.
    Parse(String),
}

impl fmt::Display for CoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "I/O error: {err}"),
            Self::NotFound(path) => write!(f, "not found: {path}"),
            Self::OutsideWorkspace(path) => {
                write!(f, "path is outside the workspace: {path}")
            }
            Self::BinaryFile(path) => write!(f, "binary file cannot be read as text: {path}"),
            Self::TooLarge(path) => write!(f, "file is too large: {path}"),
            Self::InvalidPath(path) => write!(f, "invalid path: {path}"),
            Self::AlreadyExists(path) => write!(f, "path already exists: {path}"),
            Self::PdfToolMissing(tool) => write!(f, "required PDF tool is missing: {tool}"),
            Self::GitToolMissing(tool) => write!(f, "required tool is missing: {tool}"),
            Self::OfficeToolMissing(tool) => {
                write!(f, "required Office preview tool is missing: {tool}")
            }
            Self::Sync(message) => write!(f, "sync error: {message}"),
            Self::InvalidPage(page) => write!(f, "page number out of range: {page}"),
            Self::Parse(message) => write!(f, "parse error: {message}"),
        }
    }
}

impl std::error::Error for CoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<std::io::Error> for CoreError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}

/// Convenience result alias used throughout `notes-core`.
pub type Result<T> = std::result::Result<T, CoreError>;

impl CoreError {
    /// Maps an I/O error for a path, turning `NotFound` into the dedicated variant.
    pub(crate) fn from_io(path: &Path, err: std::io::Error) -> Self {
        match err.kind() {
            std::io::ErrorKind::NotFound => Self::NotFound(path.display().to_string()),
            std::io::ErrorKind::AlreadyExists => Self::AlreadyExists(path.display().to_string()),
            _ => Self::Io(err),
        }
    }
}
