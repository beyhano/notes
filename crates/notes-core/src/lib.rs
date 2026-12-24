//! Core library for the Notes application: workspace storage, error model, and
//! the shared document IR with Markdown/HTML parsers.

#![forbid(unsafe_code)]

pub mod csv;
pub mod document;
pub mod error;
pub mod export;
pub mod html;
pub mod markdown;
pub mod office;
pub mod office_preview;
pub mod pdf;
pub mod pdf_edit;
pub mod sync;
pub mod updates;
pub mod workspace;

pub use csv::{MAX_CSV_COLUMNS, MAX_CSV_ROWS, parse_csv};
pub use document::{Block, Document, Inline};
pub use error::{CoreError, Result};
pub use export::{
    ExportOptions, document_to_csv, document_to_docx, document_to_pdf,
    document_to_pdf_with_options, document_to_pptx, document_to_xlsx,
};
pub use gridcraft_core::Region;
pub use html::parse_html;
pub use markdown::parse_markdown;
pub use office::{
    TR_TR, parse_docx, parse_pptx, parse_xlsx, parse_xlsx_with_region, xlsx_region_for_language,
};
pub use office_preview::{
    convert_docx_to_pdf_with_wordcraft, convert_office_to_pdf, convert_pptx_to_pdf_with_deckcraft,
    convert_xlsx_to_pdf_with_gridcraft,
};
pub use pdf::{
    DEFAULT_DPI, MAX_DPI, MIN_DPI, PdfRenderer, build_pdftoppm_args, cache_key, clamp_dpi,
    page_count, parse_pdfinfo_pages,
};
pub use pdf_edit::{
    PdfEditSession, PdfTextStamp, RectKind, map_normalized_point, normalize_rotation, text_matrix,
    validate_page,
};
pub use sync::{
    GitSync, MAX_GIT_ERROR_CHARS, SyncOutcome, SyncStatus, has_embedded_credentials,
    parse_ahead_behind, parse_branch, sanitize_remote, truncate_stderr,
};
pub use updates::{
    AvailableUpdate, InstallOutcome, UpdateAsset, UpdatePlatform, check_for_update,
    current_platform, download_update, install_update, is_newer_version, normalize_version,
    parse_latest_release, parse_sha256_digest, sanitize_asset_name, select_asset,
    update_user_agent, updates_directory, validate_asset_url,
};
pub use workspace::{
    DirEntry, LocalFsBackend, MAX_BINARY_FILE_BYTES, MAX_TEXT_FILE_BYTES, READ_HARD_LIMIT_BYTES,
    SearchHit, Workspace, WorkspaceBackend, is_readable_file, normalize_relative,
    read_bytes_with_limit, read_text_with_limit,
};
