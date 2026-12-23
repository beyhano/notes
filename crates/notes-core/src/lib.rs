//! Core library for the Notes application: workspace storage, error model, and
//! the shared document IR with Markdown/HTML parsers.

#![forbid(unsafe_code)]

pub mod document;
pub mod error;
pub mod html;
pub mod markdown;
pub mod pdf;
pub mod workspace;

pub use document::{Block, Document, Inline};
pub use error::{CoreError, Result};
pub use html::parse_html;
pub use markdown::parse_markdown;
pub use pdf::{
    DEFAULT_DPI, MAX_DPI, MIN_DPI, PdfRenderer, build_pdftoppm_args, cache_key, clamp_dpi,
    page_count, parse_pdfinfo_pages,
};
pub use workspace::{
    DirEntry, LocalFsBackend, MAX_TEXT_FILE_BYTES, READ_HARD_LIMIT_BYTES, SearchHit, Workspace,
    WorkspaceBackend, is_readable_file, normalize_relative, read_text_with_limit,
};
