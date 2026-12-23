# Notes — Implementation Plan

Each milestone must compile, pass `cargo fmt --check`, `cargo clippy -- -D warnings`, and `cargo test`.

## M0 — Workspace and core storage

- Convert root into a Cargo workspace: `crates/notes-core` (lib) + `crates/notes-app` (bin `notes`, keeps GPUI hello shell).
- `notes-core`: `error.rs` (`CoreError`, `Result` alias), `workspace.rs` (`WorkspaceBackend` trait, `LocalFsBackend`, `Workspace`), `lib.rs` re-exports.
- Workspace ops: `list_dir`, `read`, `write` (atomic temp+rename), `create_file`, `create_dir`, `rename`, `delete`, `search` (basic text scan).
- Path safety: reject absolute paths and `..`/root components; all mutations stay inside the workspace root.
- Tests: temp-dir workspace tests (CRUD, atomic save, traversal rejection, search).

## M1 — UI shell

- File tree, tabs, custom multiline editor (`EntityInputHandler`), Ctrl+S save, status bar, theme, shortcuts, welcome screen, folder picker via GPUI `prompt_for_paths`.
- Config persistence (`~/.config/notes/config.json`).

## M2 — Preview pipeline

- `document.rs` IR, `markdown.rs` (pulldown-cmark), `html.rs` (html5ever).
- Shared GPUI renderer, debounced preview, local images, split view toggle.

## M3 — Search, palette, polish

- Search panel wired to `Workspace::search`, command palette (Ctrl+P), unsaved-change modals, error surfaces.

## M4 — PDF

- `pdf.rs`: `pdfinfo` + `pdftoppm`, page cache keyed by (path, mtime, page, dpi), `PdfView` with page navigation/zoom, missing-tool message.

## M5 — Hardening

- Edge cases (binary, large files, deleted paths), cross-platform checks, final polish.
