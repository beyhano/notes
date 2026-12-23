# Notes

Notes is a local, file-based desktop note-taking application built with Rust and GPUI. Open a folder as a workspace and edit real `.md`, `.markdown`, `.txt`, and other text files directly on disk — no database, account, or network connection is required.

## Features

- Folder workspace with a lazy file tree; create, rename, duplicate, reveal, and delete files/folders from the right-click context menu (or Ctrl/Cmd+N for a new file). Only readable/supported files are listed — binary, archive, image, media, and executable files are hidden, while PDFs remain visible for preview.
- Filesystem watching via `notify` with a ~300 ms debounce: external changes refresh the tree and command-palette file list, reload unmodified open files from disk, preserve unsaved edits with a conflict warning, warn when an open file is removed, and invalidate/reload preview caches (HTML/Office/CSV) and the active PDF view (preserving the current page). `.git` and `target` are ignored; watcher startup failure is non-fatal.
- Draggable dividers to resize the sidebar and the Markdown editor/preview split; pane sizes are persisted in the config file.
- Markdown formatting toolbar and editor shortcuts for bold, italic, strikethrough, inline code, headings, lists, tasks, quotes, code blocks, and links; changes show immediately in the live preview.
- File-tree multi-select (Ctrl/Cmd+click, Shift+click) and right-click context menus with Open, Export as PDF… / Export as DOCX… / Export as PPTX… / Export as XLSX… / Export as CSV… (single exportable files), New File/Folder, Rename, Duplicate, Copy Path/Name/Paths, Refresh, Reveal in File Manager, and Delete.
- Tab right-click menus for Close, Close Others, Close All, Export as PDF… / Export as DOCX… / Export as PPTX… / Export as XLSX… / Export as CSV… (exportable files), and Copy Path/Name; editor right-click menus for Cut, Copy, Paste, Select All, and Markdown formatting actions (with bulk unsaved-changes prompts when closing multiple dirty tabs).
- Tabs with dirty indicators and unsaved-changes prompts on tab close and window close.
- Multiline text editor with cursor/selection movement, clipboard support, undo/redo, and basic Markdown syntax highlighting.
- Live Markdown preview split view with debounced parsing and local image support.
- Static HTML structural preview (scripts and external resources are not loaded or executed).
- PDF viewing with in-process rendering via `hayro` (pure Rust), page navigation, zoom presets, and a rendered-page cache. Poppler (`pdfinfo`/`pdftoppm`) remains only as a fallback when `hayro` cannot parse or render a document.
- In-app PDF editing: rotate, move, insert blank pages, delete pages (with confirmation), merge another PDF in-process with `lopdf` (deep-copying page object graphs so annotations, resources, and app-created text stamp metadata are preserved; Poppler `pdfunite` remains only as a fallback for files `lopdf` cannot import), and add visual annotations (box, highlight, freehand ink, sticky notes) plus visible text stamps. Text stamps embed a per-stamp subset of the bundled Noto Sans font (Type0/Identity-H with a ToUnicode CMap) so text is selectable/extractable and supports Turkish and other Unicode characters. Stamps created in-app are recorded in page metadata (`/NotesTextStamps`): with the Select tool you can click a stamp to select it, drag it to move it, and delete it with the Delete Text button or Delete/Backspace key. Edits save immediately with atomic writes; sticky notes use UTF-16BE strings for Unicode text including Turkish.
- In-app PDF export for Markdown (including unsaved editor content), HTML, DOCX, XLSX, PPTX, CSV, and plain text files, with no external tools required. Documents are laid out on A4 pages (headings, paragraphs with inline styles, lists, code blocks, blockquotes, tables, images, thematic breaks) using embedded, subsetted Noto Sans Regular/Bold/Italic/BoldItalic and Noto Sans Mono fonts (Type0/Identity-H with ToUnicode CMaps, so text is selectable and Turkish/Unicode characters extract correctly). Local relative PNG and JPEG images are resolved against the source document's directory, embedded as PDF image XObjects (PNG alpha is composited over white; JPEG data is embedded directly), deduplicated, and scaled to fit the content width/page height; unsafe paths (absolute, `..`, URLs/schemes), missing/unreadable files, non-image extensions/content, and oversized files/images fall back to the `[Image: alt]` placeholder. `http`/`https`/`mailto` links become clickable link annotations for every wrapped line segment (other URLs stay styled text only). Pages show a right-aligned `n / N` footer by default (configurable via `ExportOptions { page_numbers }`). Export is available from the tree and tab context menus and the command palette; it asks for a destination (appending `.pdf` if missing) and writes atomically in the background with localized status/error feedback.
- In-app DOCX export for Markdown (including unsaved editor content), HTML, DOCX, XLSX, PPTX, CSV, and plain text files, via `craft-wordmodel` + `craft-docx` with no external tools required. The shared IR maps to Word structures: headings use built-in `Heading1`–`Heading6` styles, paragraphs preserve bold/italic/strikethrough/underline runs, hyperlinks, line breaks, and monospaced shaded inline code; code blocks become shaded monospace paragraphs (one per line, capped like PDF export); block quotes become indented italic gray paragraphs; lists become indented hanging-indent paragraphs prefixed with `• ` or `1. ` markers (not native Word list numbering); tables use the built-in `TableGrid` style with a bold repeating header row; and thematic breaks become bottom-bordered paragraphs. Local relative PNG/JPEG images are embedded as DOCX media (deduplicated, scaled to fit the content width/height at 96 DPI, same safety/pixel/size caps as PDF export); missing, unsafe, remote, corrupt, or oversized images fall back to `[Image: alt]` text. The source file stem is written to the document title core property. Export is available from the tree and tab context menus and the command palette; it proposes `<stem>.docx` (appending `.docx` if missing), asks for a destination, and writes atomically in the background with localized status/error feedback.
- In-app PPTX export for Markdown (including unsaved editor content), HTML, DOCX, XLSX, PPTX, CSV, and plain text files, via `craft-pptx` + `craft-drawingml` with no external tools required. The shared IR is built into 16:9 slides (960 × 540, default blank master/layout): headings of level 1–2 start a new slide and become its title placeholder, lower heading levels become larger bold body paragraphs, and body text preserves bold/italic/strikethrough runs, monospace inline code, and hyperlinks. Lists use `• ` / `1. ` text markers with paragraph indentation, block quotes use italic indented `> ` paragraphs, code blocks become smaller monospace paragraphs, thematic breaks become a `────────` paragraph, and images (block and inline) become `[Image: alt]` placeholders. Slides also split when estimated content exceeds per-slide limits (12 blocks, ~1,800 characters, 18 lines, or the body box), and tall tables split across slides with the header row repeated. Tables use `ShapeKind::Table` with a bold header row and are capped at 25 rows per shape and 12 columns (2,000 source rows total). The source file stem is stored in the presentation title core property; export is available from the tree and tab context menus and the command palette, proposes `<stem>.pptx` (appending `.pptx` if missing), asks for a destination, and writes atomically in the background with localized status/error feedback.
- In-app XLSX export for Markdown (including unsaved editor content), HTML, DOCX, XLSX, PPTX, CSV, and plain text files, with no external tools required. The shared IR is written as a minimal OOXML workbook using inline strings (`t="inlineStr"`, no `sharedStrings` part): each top-level table becomes a worksheet named from the nearest preceding heading (sanitized per Excel rules — at most 31 characters, `[]:*?/\` replaced, non-empty, duplicate names get numeric suffixes) or `SheetN`; the header row uses the bold style (`cellXfs` index 1), and column widths are estimated from content lengths. Documents without top-level tables export a single `Sheet1` with headings, paragraphs, code lines, list items, and block quotes as single-column rows (an empty document produces an empty `Sheet1`); nested tables inside lists/quotes are ignored. Inputs are capped at 20 sheets, 2,000 rows per sheet (including the header row), 100 columns, and 32,767 characters per cell, and cells are plain text (no formulas, number/date types, or styling beyond the bold header). Export is available from the tree and tab context menus and the command palette, proposes `<stem>.xlsx` (appending `.xlsx` if missing), asks for a destination, and writes atomically in the background with localized status/error feedback.
- In-app CSV export for Markdown (including unsaved editor content), HTML, DOCX, XLSX, PPTX, CSV, and plain text files. The shared IR is serialized as RFC 4180 CSV (UTF-8 with a leading BOM for Excel compatibility; records terminated by CRLF; fields containing commas, double quotes, CR, or LF are quoted with embedded quotes doubled; multiple top-level tables are separated by one empty line). Each top-level table writes its header row and data rows; documents without tables write headings, paragraphs, code lines, list items, and block quotes as single-column rows; an empty document produces empty output (no BOM). Caps match XLSX export (2,000 rows, 100 columns, 32,767 characters per cell) and nested tables inside lists/quotes are ignored. Values are plain text (no formulas or typed numbers/dates). Export is available from the tree and tab context menus and the command palette, proposes `<stem>.csv` (appending `.csv` if missing), asks for a destination, and writes atomically in the background with localized status/error feedback.
- Native read-only Office document previews for `.docx`, `.xlsx`, and `.pptx` (no LibreOffice or external tools required). DOCX files are read with `craft-docx` (WordCraft's OOXML reader) and converted to the shared preview renderer (headings resolved from styles/outline levels, paragraphs with bold/italic/strikethrough runs and hyperlinks, bullet/numbered lists, tables), with the original hand-written DOCX parser kept as a fallback; XLSX sheet tables with shared strings, numbers, booleans, and formulas, plus number/date formatting via `gridcraft-numfmt` (dates, percentages, currency/accounting, and custom format codes from `styles.xml`, with General fallback) using regional display settings that follow the app language (English en-US, Turkish tr-TR with custom CLDR-style conventions, German de-DE): separators, month/weekday names, AM/PM, and system dates re-format immediately when the language changes; formula cells show cached results when present and otherwise display `=formula` text (formulas are not evaluated); PPTX slides are read with `craft-pptx` (title placeholders or first text body as level-2 headings, remaining text bodies as paragraphs with bold/italic/strikethrough runs and links, tables as tables) with the original hand-written PPTX parser kept as a fallback.
- Read-only CSV spreadsheet preview: first row as headers with grid rows, automatic comma/semicolon/tab delimiter detection, RFC 4180 quoting (including embedded delimiters, quotes, and newlines), UTF-8 BOM stripping, Windows-1254 fallback for Turkish Excel exports, and caps of 2000 rows and 100 columns.
- Workspace search with line results, debounce, background execution, and stale-result cancellation.
- Command palette with file matching, navigation commands (including Export Active File as PDF, Export Active File as DOCX, Export Active File as PPTX, Export Active File as XLSX, and Export Active File as CSV), and keyboard support.
- Light and dark themes, persisted preferences, and distraction-free status bar feedback.
- English, Türkçe, and Deutsch UI languages: cycle the EN/TR/DE language button at the bottom of the activity bar, or choose a language directly from the command palette (`Language: English`, `Language: Türkçe`, `Language: Deutsch`). The selected language is persisted in the config file.
- Large text files over 2 MB open read-only up to a 16 MB hard limit.
- Atomic saves; saves to externally deleted or renamed files report an error instead of recreating them.

## Requirements

- Rust toolchain with Cargo (project uses the Rust 2024 edition; a recent stable toolchain is recommended).
- Linux desktop build dependencies required by GPUI (the `gpui_platform` dependency enables Wayland and X11).
- `poppler-utils` is optional for normal PDF viewing, page counting, and merging (all work in-process via `hayro` and `lopdf`); it provides the fallback `pdfinfo`/`pdftoppm` path and the `pdfunite` fallback for PDFs `lopdf` cannot import.

## Build and Run

From the repository root:

```sh
cargo build -p notes
cargo run -p notes
```

The binary is named `notes`.

## Keyboard Shortcuts

On macOS, use Cmd where Ctrl is shown; on Linux/Windows, use Ctrl.

| Shortcut | Action |
| --- | --- |
| Ctrl/Cmd+O | Open folder |
| Ctrl/Cmd+S | Save active file |
| Ctrl/Cmd+N | New file |
| Ctrl/Cmd+W | Close active tab |
| Ctrl/Cmd+Tab | Next tab |
| Ctrl/Cmd+Shift+Tab | Previous tab |
| Ctrl/Cmd+P | Open command palette |
| Ctrl/Cmd+Shift+F | Focus search |
| Ctrl/Cmd+B | Bold in the Markdown editor; toggle sidebar outside the editor |
| Ctrl/Cmd+I | Italic in the Markdown editor |
| Ctrl/Cmd+K | Insert/select a Markdown link in the Markdown editor |
| Ctrl/Cmd+E | Toggle preview pane |
| Ctrl/Cmd+Shift+T | Toggle theme |

Tree file operations (new file/folder, rename, duplicate, delete, copy path, reveal, refresh) are available from the right-click context menu; F2 and Delete are not bound to keys.

## Configuration

Preferences (theme, language, last-opened folder, sidebar width, and preview split ratio) are stored as JSON in:

- Linux/Unix-like systems: `$XDG_CONFIG_HOME/notes/config.json`, falling back to `$HOME/.config/notes/config.json`
- Windows: `%APPDATA%/notes/config.json`

## Project Structure

```text
crates/
  notes-core/   Core storage, workspace safety, Markdown/HTML parsing, PDF rasterization/editing, and PDF/DOCX/PPTX/XLSX/CSV export
  notes-app/    GPUI desktop application (AppShell, editor, tree, preview, PDF view, search, palette)
docs/           Design document and implementation plan
```

`notes-core` has no GPUI dependency. `notes-app` calls core APIs and runs file I/O, parsing, search, and PDF rasterization on GPUI's background executor.

## Testing and Checks

From the repository root:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo build -p notes
```

## Known Limitations

- The MVP is fully local: no sync, accounts, authentication, or network calls.
- Local images only; remote `http(s)` images are displayed as alt text and URL rather than fetched.
- HTML preview is a safe static rendering; scripts and external styles/resources are not executed or loaded.
- PDF rendering uses `hayro` in-process; if `hayro` cannot handle a PDF it falls back to Poppler (`pdfinfo`/`pdftoppm`), which must be installed on `PATH` for that fallback. Merging is in-process via `lopdf`; `pdfunite` from Poppler is only a fallback for encrypted/unsupported source PDFs.
- Files larger than 2 MB open read-only, with a hard limit of 16 MB; larger or binary files show an error.
- File watching uses `notify`; changes on network filesystems may not emit events, and watcher startup failure leaves manual refresh available. External reload of an unmodified editable file resets its cursor/selection and undo history; own-save events are harmless no-ops for clean tabs. `.git` and `target` changes are ignored.
- No WYSIWYG Markdown editing; the editor remains plain text with line-based highlighting.
- PDF editing changes pages/annotations only; existing PDF text is not edited, and annotation tools use fixed default colors. Merging deep-copies the source page object graphs (pages, contents, resources, annotations, links, and `/NotesTextStamps` metadata) in-process; source document-level metadata, outlines/bookmarks, and forms/optional-content catalogs are not imported. If `lopdf` cannot import the source (for example an encrypted PDF), the `pdfunite` fallback is used, which drops app stamp metadata for the merged pages. Text stamps use the bundled Noto Sans Regular font, subset to the glyphs used by each stamp (only a few KB per stamp; falls back to embedding the full font if subsetting fails); missing glyphs fall back to `?`, newlines are ignored, and stamping is not a full text editor. In-app selection/move/delete applies only to stamps created by this app (metadata lives on the page, and deleting a stamp leaves its font objects unused).
- PDF export is a document layout, not a pixel-perfect renderer: code blocks use a light gray background, tables split across pages, and very large inputs are capped (2000 pages, 100,000 blocks, 5,000 code lines per block, 12 table columns, bounded text/nesting, 256 images, 8 MiB per image, and 16 MP decoded pixels). Images are limited to local relative PNG/JPEG files (no remote/data URLs or other formats); alpha is composited over white; JPEG CMYK is embedded with an inverted `Decode` array; block images scale to the content width (or page height if taller) and are centered, and inline images are rendered as blocks between paragraph/heading text (inline images inside list items and table cells remain placeholders). There is no text wrapping around images, headers/footers other than the optional page numbers, or table of contents. Markdown export uses the current editor buffer, including unsaved edits; plain text is split into paragraphs on blank lines. Missing glyphs fall back to `?`. Exporting PDFs to PDF is not supported.
- DOCX export writes a structural Word document, not a pixel-perfect conversion: lists are text-prefixed indented paragraphs rather than native Word numbering, block quotes use indented italic gray paragraphs instead of Word's built-in centered Quote style, code blocks are per-line monospace paragraphs with light paragraph shading (no syntax highlighting), and thematic breaks are bottom-bordered empty paragraphs. Heading styles, table borders/style, and exact fonts/theme rendering follow the bundled WordCraft defaults; there is no table of contents, header/footer, page numbering, or text wrapping around embedded images. Local relative PNG/JPEG images only (missing/unsafe/remote/corrupt/oversized images become `[Image: alt]` text; PNG indexed-color images fall back to the placeholder), hyperlinks are written as Word hyperlinks, and inputs share PDF export caps (100,000 blocks and output paragraphs, bounded text/code lines, 12 table columns, 2,000 table rows, 256 images, 8 MiB per image, 16 MP decoded pixels, 16 nesting levels). Exporting PDFs to DOCX is not supported.
- PPTX export writes a structural slide deck, not a pixel-perfect PowerPoint theme: the default blank master/layout and bundled craft-pptx theme are used, with no speaker notes, animations, transitions, charts, or per-slide themes. Slides split at level 1–2 headings and when estimated content limits are reached; non-title headings are bold body paragraphs, lists and quotes use text prefixes plus paragraph indentation (not native PowerPoint bullets), and code is monospace text without syntax highlighting. Tables are real DrawingML tables with a bold header row, capped at 25 rows per table shape and 12 columns, and split across slides when tall (repeating the header). Local/remote images are not embedded—both block and inline images become `[Image: alt]` placeholders. Inputs share PDF/DOCX text/nesting caps plus 500 slides, 500 code lines per block, 500-character table cells, and 2,000 source table rows. Exporting PDFs to PPTX is not supported.
- XLSX export writes a minimal structural workbook using inline strings, not a full Excel styling/formatting engine: one worksheet per top-level table, a bold header row, estimated column widths, and text-only cells (no formulas, number/date/boolean types, merged cells, images, charts, or extra styling); nested tables are omitted and inputs share the caps above (20 sheets, 2,000 rows including header, 100 columns, 32,767 characters per cell). CSV export is plain RFC 4180 text with a UTF-8 BOM for non-empty output, CRLF records, and empty-line-separated tables; it always uses commas (not semicolons) and writes text without typed values or formulas. Exporting PDFs to XLSX/CSV is not supported.
- Bundled assets: Noto Sans Regular, Bold, Italic, BoldItalic, and Noto Sans Mono Regular (Copyright 2022 The Noto Project Authors), licensed under the SIL Open Font License 1.1; license text is in `crates/notes-core/assets/fonts/OFL-NotoSans.txt`. Each exported PDF embeds subsetted copies containing only the glyphs it uses.
- Office previews are structural and read-only: images, charts, themes, and exact layout/formatting fidelity are not rendered. DOCX headers/footers, notes, comments, and drawings are ignored (tracked deletions are skipped; links are shown as links), and large documents are capped at 10,000 output units (blocks/list items/table rows) and 2,000 rows per table. PPTX shapes/images/charts/diagrams, speaker notes, animations, transitions, and empty placeholders are ignored; slide text uses each shape's own text (placeholder text inheritance is not resolved), and large presentations are capped at 500 slides, 10,000 output units, and 2,000 rows × 100 columns per table. XLSX number/date formatting uses `gridcraft-numfmt` with regional display settings that follow the app language (en-US, custom tr-TR, and de-DE): separators, month/weekday names, AM/PM, and built-in system dates follow the selected language (both in previews and exported PDFs); formulas are not evaluated—cells with a cached result show it, and cells without one show `=formula` text (shared-formula references without their own formula text render empty unless cached); sheet previews are capped at 500 rows and 50 columns per sheet; PPTX tables are flattened into slide paragraphs.
- CSV previews are read-only and not editable in the app (use a plain text editor or an external spreadsheet tool to edit); previews are capped at 2000 rows and 100 columns, and non-UTF-8 files are decoded as Windows-1254.
