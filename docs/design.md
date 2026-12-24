# Notes — Design Document

## Understanding Summary

- Rust + GPUI 0.3 desktop note-taking application with a VS Code-like interface.
- Users open a folder (workspace); notes live as real `.md` files on disk. No database.
- File tree shows directories and only readable/supported files (`.md/.markdown`, `.html/.htm`, `.pdf`, and text files). Binary/archive/executable files (zip, exe, images, media, etc.) are hidden. `.md/.markdown` open in editor + live preview; `.html/.htm` in structural preview; `.pdf` rasterized preview; other text files open as plain text.
- UI: activity bar, sidebar file tree, tab bar, split editor/preview, status bar, search, theme selection, command palette (Ctrl+P), keyboard shortcuts.
- Saving is explicit via Ctrl+S, with dirty indicator and unsaved-changes prompt on close.
- Target: desktop cross-platform (Linux Wayland/X11 primary), poppler required for PDF.
- MVP is fully local: no network, no sync, no auth. Core architecture leaves seams (backend trait, session layer) so sync/auth can be added later.

## Assumptions

- Single user, local, no network, no sync in MVP.
- Markdown preview covers GFM basics: headings, paragraphs, bold/italic, lists, task lists, code blocks, links, quotes, tables, local images.
- HTML preview is safe, static structural rendering; scripts are never executed and external resources are not loaded.
- PDF preview is page-by-page with configurable DPI; rendered pages are cached.
- Preview updates are debounced (~150 ms); acceptable performance up to a few thousand files.
- No `unsafe` code in either crate; library APIs verified against Context7/source before use.

## Non-Goals (MVP)

- WYSIWYG markdown editing.
- Markdown/HTML/PDF conversion or import.
- Embedded browser / WebView.
- Cloud sync, accounts, authentication.
- Plugin system, file watching (manual refresh only).

## Decision Log

| # | Decision | Alternatives considered | Why |
|---|----------|-------------------------|-----|
| D1 | Cargo workspace with `notes-core` (no gpui) + `notes-app` (binary `notes`) | Single crate with module boundaries; per-format renderers | Enforces the core/UI boundary at compile time, keeps core unit-testable, enables future CLI/sync reuse. |
| D2 | Files as source of truth in a user-chosen folder | SQLite / app-managed store; fixed default folder | Interoperable with external editors and git; matches VS Code mental model. |
| D3 | Shared `Block`/`Inline` IR rendered by one GPUI renderer | Separate renderers per format; HTML→Markdown conversion | Consistent look and one rendering path; HTML→MD is lossy. |
| D4 | HTML parsed with `html5ever` into IR; scripts/styles skipped; inline CSS ignored | WebView; raw source view | No embedded browser in GPUI; safe and static. |
| D5 | PDF via `pdftoppm`/`pdfinfo` subprocess with PNG cache keyed by (path, mtime, page, dpi) | In-process pdfium | Simplest, no extra crate; poppler present on target systems; clear error if missing. |
| D6 | Custom multiline editor on `EntityInputHandler` | External editor component; single-line input | Only viable option in GPUI 0.3 without heavy dependencies; full control. |
| D7 | Explicit save (Ctrl+S) with atomic write (temp file + rename) | Autosave; non-atomic write | Predictable for file-based notes; atomic write avoids corruption. |
| D8 | `WorkspaceBackend` trait with `LocalFsBackend`; no auth stubs | Direct `std::fs` calls; premature auth layer | Minimal seam for future sync/auth without YAGNI scaffolding. |
| D9 | Paths normalized relative to workspace; `..`/outside mutations rejected | Trust user paths | Prevents accidental writes outside the opened folder. |
| D10 | Theme and last-opened folder persisted in `~/.config/notes/config.json` | In-memory only; workspace-local config | Simple persistence of user preferences. |
| D11 | Local relative images only; `http(s)` images shown as alt + URL | Load remote images | MVP has no network. |
| D12 | Command palette matches file names by prefix/substring | Fuzzy matching | Simple and predictable. |
| D13 | File tree/palette list only readable/supported files; binary/archive/executable files hidden | Show everything and fail on open | User request: only readable files should appear. PDF stays visible despite being binary because it is supported. |
| D14 | Sidebar width and editor/preview split ratio are drag-resizable and persisted | Fixed widths | User reported split panes could not be resized; persisted layout keeps preference across sessions. |
| D15 | Markdown formatting toolbar + shortcuts operate on selection (no WYSIWYG) | WYSIWYG editor; shortcuts only | User chose toolbar + shortcuts; WYSIWYG in GPUI would require rewriting the editor. Formatting stays plain markdown, preview shows the result. |
| D16 | Custom right-click context menus for tree, tabs, and editor + tree multi-select | Toolbar-only actions | User requested right-click menus and more features; GPUI has no built-in context menu, so an overlay at pointer position is used. |
| D17 | UI i18n with English/Turkish/German, default English, switchable via activity bar and palette | English-only; system-locale auto-detect | User requested tr/en/de support; deterministic default avoids env-dependent behavior, explicit switch persists in config. |
| D18 | Office documents parsed natively (zip + XML → Document IR), read-only preview | LibreOffice→PDF conversion; external tools | User chose native parsing: no external runtime dependency, safe, reuses the existing preview renderer; fidelity limited to structure/text. |
| D19 | PDF editing via lopdf: page ops, merge (pdfunite), visual annotations; immediate atomic save | Full in-place text editing; external editor integration | Rust has no reliable reflow/text-edit path; page operations and annotations are feasible locally and cover practical edits. Existing text editing stays external. |
| D20 | CSV rendered read-only as a table via RFC 4180 parser (delimiter auto-detect, UTF-8/Windows-1254) | Plain-text editor only | User expects spreadsheet-like display like XLSX; table IR reuses the existing preview renderer. |
| D21 | Adopt `hayro` for in-process PDF rasterization (Poppler kept as fallback + merge) | Keep pdftoppm-only; pdfium | Same pure-Rust rasterizer used by PdfCraft; removes the mandatory external PDF viewer tool for normal viewing while preserving a fallback for hard files. |
| D22 | Adopt `gridcraft-numfmt` + `gridcraft-core` (pinned git rev) for XLSX number/date formatting | Keep raw cell values; hand-write format engine | Reuses GridCraft's Excel format-code engine (dates, percentages, currency, custom formats) instead of showing serial numbers; git dependency pinned to a commit. |
| D23 | Adopt `craft-docx` + `craft-wordmodel` (pinned git rev) for DOCX reading, legacy parser as fallback | Keep hand-written DOCX parser | Reuses WordCraft's bounded OOXML reader for styles/lists/runs/tables; fallback preserves existing behavior for files the new reader rejects. |
| D24 | Adopt `craft-pptx` (same craft-libs rev) for PPTX reading, legacy parser as fallback | Keep hand-written PPTX parser | Reuses the PresentationML model for slide order, rich runs and tables, with fallback for files the new reader rejects. |
| D25 | PDF visible text stamp via embedded Noto Sans Type0/Identity-H font + ToUnicode (ttf-parser) | Sticky-note only; system fonts; craft-font-subset | Produces selectable/extractable Unicode (Turkish) text drawn into the page without HarfBuzz/C++ subsetting; full font embedded (~620 KB per save) as MVP tradeoff. |
| D26 | Workspace file watching via `notify` with debounced reconciliation | Manual refresh only | External changes (tree, editors, previews) should appear automatically; dirty editor buffers are protected from being overwritten. |
| D27 | Font subsetting via pure-Rust `subsetter` for PDF text stamps (full-font fallback) | Keep full 620 KB font; craft-font-subset (HarfBuzz C++) | Shrinks each text stamp to only the glyphs used (a few KB) without adding a C++ toolchain dependency; remapped glyph IDs drive content/ToUnicode/widths. |
| D28 | In-app PDF stamp management: stamp metadata in page custom key + Select-tool hit-test/drag/Delete | Leave stamps static; PDF annotations | Lets users move/remove their own stamps without changing content-stream rendering; metadata lives on the page and survives our in-process merge. |
| D28b | In-process PDF merge via lopdf page object-graph copy (pdfunite fallback) | Keep pdfunite-only | Preserves `/NotesTextStamps` metadata, resources and annotations across merged pages and removes the poppler dependency for merging. |
| D30 | XLSX number/date formatting follows UI language region (en-US, de-DE, custom tr-TR) and uncached formula cells show `=formula` | Always en-US; evaluate formulas | Regional display matches the chosen language; cached formula results are shown, uncached ones expose the formula text rather than appearing empty; full formula evaluation is left to a future GridCraft engine integration. |
| D31 | DOCX export via craft-docx/craft-wordmodel built from the shared Document IR | Build a ZIP/XML writer by hand; PDF-only export | Reuses WordCraft's writer for valid OOXML output with headings/runs/tables; IR mapping keeps features consistent with previews and PDF export. |
| D32 | PPTX export via craft-pptx built from the shared Document IR | Hand-written PresentationML writer | Completes Office export with the already-adopted PresentationML crate; simple slide splitting and text/table mapping, images as placeholders. |
| D33 | XLSX export via minimal zip+XML writer; CSV export RFC 4180 with BOM | GridCraft engine writer; external tools | Tables in the IR are already formatted text, so a small OOXML writer (sheet per table, inline strings, bold headers) suffices and avoids heavy model wiring; CSV uses standard quoting/BOM for Excel compatibility. |
| D34 | XLSX reading/preview uses GridCraft engine (gridcraft-xlsx/model/calc) to recalculate formulas; legacy parser fallback | Cached formula values only | Real formula evaluation (SUM/IF/AVERAGE, cross-sheet refs, error values) plus GridCraft styles/numfmt; fallback keeps previously supported workbooks working. |
| D35 | Optional Git sync via system `git` CLI; auth optional/delegated to git credential helpers; no credentials stored | Built-in account system; sync provider with stored tokens | User required auth to be optional. Git provides remote transport and auth delegation without new crates; local usage stays fully offline/auth-free, conflicts abort cleanly, never force-push. |
| D36 | IR tables carry optional horizontal spans; preview weights columns by content; DOCX frame paragraphs not headings | Equal-width columns, ignore merges | Real-world DOCX tables (merged section titles, ragged rows) rendered unreadably; span-aware weighted preview keeps structure readable without full Word layout; exporters flatten spans where unsupported. |
| D37 | Office files open directly in rendered page view using bundled pure-Rust engines: WordCraft for DOCX, GridCraft for XLSX, DeckCraft for PPTX (cached pages, read-only viewer, silent structural fallback) | Opt-in button/mode UI; structural-only; external converter tools | Users expect Office files to open looking like the document, not structural text or a conversion dialog; the storytold engines render real-world files faithfully in-process with no external dependency, and DOCX never falls back to LibreOffice. |
| D38 | Office→PDF export reuses the high-fidelity conversion (WordCraft/GridCraft/DeckCraft cached PDF), structural export only as fallback | Structural IR PDF export for Office files | Exporting an opened Office file must preserve the original form (tables/spans/images/stamps); the structural exporter flattens and drops layout, which users see as corrupting the original document. |
| D39 | Adopt GridCraft engine for XLSX and DeckCraft engine for PPTX visual rendering/PDF export; drop LibreOffice path entirely | LibreOffice for XLSX/PPTX; structural-only | Both engines are open source, pure Rust, and already part of the storytold ecosystem; they remove the optional system LibreOffice dependency and render spreadsheets/slides faithfully in-process. |
| D40 | Release packaging: Linux x86_64 AppImage (AppDir + appimagetool) and Windows x64 per-user Inno Setup installer, built by GitHub Actions on tag/dispatch; `scripts/release.sh` bumps version, validates, commits, tags and pushes | Manual per-machine builds only; MSI/MSIX packaging | Gives non-developers one-file downloads for both platforms; GitHub runners supply OS-specific toolchains, and the installer/AppImage scripts stay small and reproducible locally; the release script makes cutting a release one command. |
| D41 | Free auto-update via public GitHub Releases API (unauthenticated): startup background check, palette Check/Install Update; AppImage self-replace, Windows silent setup, structural/downloaded fallback | Paid update services; Tauri updater; manual downloads only | Public repo releases are free and need no token; unauthenticated API is rate-limit-safe for a desktop app; per-platform safe install paths keep user control and offline default intact except one check request (configurable off). |
| D29 | In-app PDF export for documents via IR → lopdf layout engine with subsetted Noto Sans fonts | External LibreOffice/converter; HTML print | No external runtime dependency; reuses the shared IR and subset/Type0 font stack; layout is intentionally simple (wrapping, headings, lists, code, tables) with placeholder images and non-clickable links. |

## Architecture

```
notes/                      (Cargo workspace, edition 2024)
├─ crates/
│  ├─ notes-core/           (library — no gpui dependency)
│  │  └─ src/{lib,workspace,document,markdown,html,pdf,search,error}.rs
│  └─ notes-app/            (binary: `notes` — GPUI UI)
│     └─ src/{main,app,config,editor,tree,tabs,preview,pdf_view,palette,search_ui,theme,keymap}.rs
```

- Dependency direction is one-way: `notes-app → notes-core`.
- `notes-core` exposes synchronous APIs; the app runs them on GPUI's background executor.
- `#![forbid(unsafe_code)]` in both crates.
- Dependencies are added with `cargo add`; versions verified before use.

## Core (`notes-core`)

### Workspace and storage seam

- `trait WorkspaceBackend`: `list_dir`, `read`, `write`, `create_file`, `create_dir`, `rename`, `delete`, `search`.
- `LocalFsBackend`: `std::fs` implementation (MVP only).
- `Workspace { root, backend: Box<dyn WorkspaceBackend> }`.
- All paths normalized relative to the workspace root; mutations outside the root (including `..`) are rejected.
- Future sync/auth: a remote backend implements the same trait; authentication wraps the backend as a separate session layer. No auth stubs in MVP.

### Error model

`CoreError` variants: `Io`, `NotFound`, `OutsideWorkspace`, `PdfToolMissing`, `Parse`, `BinaryFile`, `TooLarge`, etc. No panics/unwraps in library code; the UI maps errors to user-facing messages.

### Document IR

- `Document { blocks: Vec<Block> }`
- `Block`: `Heading`, `Paragraph`, `CodeBlock { lang, code }`, `List { ordered, items }`, `BlockQuote`, `Table`, `Image`, `ThematicBreak`.
- `Inline`: `Text`, `Bold`, `Italic`, `Strikethrough`, `Code`, `Link { text, url }`, `Image { alt, src }`, `LineBreak`.

### Markdown parser

`pulldown-cmark` with GFM tables and task lists → IR. Supports headings, lists, code fences, tables, quotes, links, local images.

### HTML parser

`html5ever` → IR. Maps `h1-h6, p, ul/ol/li, blockquote, pre/code, table, img, a, strong/em/s, hr`. `script/style/noscript/iframe` are dropped; unknown tags are transparent (children processed). Inline CSS is ignored. Static and safe.

### Images

Only local paths relative to the file are loaded, and only within the workspace. `http(s)://` sources are not fetched; alt text and URL are displayed.

### PDF

- `pdfinfo` for page count.
- `pdftoppm -png -r <dpi> -f N -l N` renders a page.
- Cache directory keyed by `(path, mtime, page, dpi)`; changed files re-render automatically.
- Missing tools → `PdfToolMissing`, shown as an explanatory message in the preview pane.

### Search

Case-insensitive substring search across text files in the workspace; results are `path:line` with a snippet. Skips `.git`, `target`, and binary files; supports cancellation via a flag.

## Preview pipeline (`notes-app`)

- Markdown edits trigger parsing after a ~150 ms debounce on the background executor.
- Requests carry a version id; stale results are discarded and never displayed.
- One GPUI renderer renders the shared IR for both markdown and HTML.
- Clicking a link shows the URL in the status bar; it is not opened externally in MVP.

## UI Shell (`notes-app`)

- **Layout**: narrow activity bar (Files, Search, Theme); sidebar (file tree or search panel); tab bar; content area; status bar.
- **Content area**: `.md` → editor + preview split (toggleable); `.html`/`.pdf` → full-area preview; plain text → editor only.
- **GPUI entities**: `AppShell` (workspace, tabs, active tab, theme, focus), `FileTree` (lazy-expanded nodes), `Editor` (multiline `EntityInputHandler`: cursor, selection, scroll, undo/redo, clipboard), `Preview`, `PdfView` (page images, page/zoom controls), `CommandPalette`, `SearchPanel`, `StatusBar`.
- **File tree**: click folder to expand/collapse; click file to open; new file/folder, rename, delete; refresh affected node after operations. `.git` and `target` hidden by default; binary/archive/executable files are hidden (only readable/supported files are listed).
- **Tabs**: active highlight, dirty dot, close via × or middle click; unsaved close opens Save / Don't Save / Cancel modal.
- **Editor**: plain text with basic line-based markdown highlighting (headings, code fences, bold/italic, links).
- **Markdown formatting toolbar**: buttons above the editor (Bold, Italic, Strikethrough, Inline Code, H1–H3, Bullet/Numbered/Task List, Quote, Code Block, Link) that insert or toggle markdown syntax on the selection; shortcuts Ctrl/Cmd+B (Bold in editor; sidebar toggle outside), Ctrl/Cmd+I (Italic), Ctrl/Cmd+K (Link).
- **Command palette (Ctrl+P)**: file-name prefix/substring matching plus fixed commands (Open Folder, Toggle Theme, Toggle Sidebar).
- **Search panel**: query box, results list, click opens file at line.
- **Context menus (right-click)**: custom overlay at the pointer, closed by clicking outside or Escape. File tree: Open, New File/Folder, Rename, Duplicate, Copy Path/Name, Reveal in file manager, Refresh, Delete; multi-select via Ctrl/Cmd+click and Shift+click with bulk delete/duplicate. Tab bar: Close, Close Others, Close All, Copy Path. Editor: Cut/Copy/Paste/Select All and formatting actions.
- **Theme**: light/dark palettes; settings persisted in `~/.config/notes/config.json` (theme, last-opened folder, sidebar width, editor/preview split ratio, language).
- **PDF viewing and editing**: PDF viewing renders pages in-process with `hayro` (pure Rust rasterizer, same stack as PdfCraft); Poppler (`pdfinfo`/`pdftoppm`) remains only as a fallback when hayro cannot parse a file. Page navigation, zoom presets, and a rendered-page cache (existing). PDF editing via `lopdf` (page rotate/move/insert blank/delete; merge another PDF in-process by deep-copying its page object graphs, preserving our stamp metadata and resources, with `pdfunite` only as fallback) and visual annotations (box/highlight rectangle, freehand ink, sticky note with UTF-16BE text) plus visible Unicode text stamping: embedded Noto Sans (SIL OFL 1.1) as a Type0/Identity-H font with ToUnicode CMap, subsetted per stamp (`subsetter`, fallback full font), drawn into page content so Turkish/general Unicode text is selectable and extractable. Text stamps created by the app are tracked in page metadata so the Select tool can hit-test, drag-move, and Delete them in-app, including on merged pages. Edits save atomically and immediately reload. Existing text content is not edited in place (use an external editor such as LibreOffice Draw for that).
- **Office documents**: `.docx`, `.xlsx`, `.pptx` are listed in the tree and open directly in a rendered page view like a normal document viewer (read-only page/zoom navigation; no preview-mode buttons or conversion wording in the UI). Internally: DOCX renders via the bundled pure-Rust WordCraft engine, XLSX via the bundled pure-Rust GridCraft engine (active sheet to PDF), and PPTX via the bundled pure-Rust DeckCraft engine (slides to PDF); rendered pages are cached and no external tools are required. When rendering is unavailable or fails, the app silently falls back to the structural preview (no automatic tools required for that fallback). The structural preview parses DOCX headings/paragraphs/lists/tables (horizontal spans preserved; frame-positioned paragraphs not headings; row-header flags respected), XLSX sheets as tables, PPTX slide text; images/charts/exact formatting/vertical merges are not reproduced there. PDF export of Office files reuses this high-fidelity rendering when available and otherwise falls back to the structural export.
- **CSV**: `.csv` files open read-only as a spreadsheet-style table (first row as headers) with RFC 4180 parsing, delimiter auto-detection (comma, semicolon, tab), UTF-8/BOM and Windows-1254 fallback, and row/column caps.
- **PDF export**: export Markdown, HTML, DOCX, XLSX, PPTX, CSV, and plain text documents to a real PDF via the tab/tree right-click menu ("Export as PDF…") or the command palette. For Office source files (DOCX/XLSX/PPTX), the export uses the same high-fidelity conversion as the visual preview (WordCraft for DOCX, GridCraft for XLSX, DeckCraft for PPTX), so the exported PDF preserves the original layout, images and merged cells; otherwise it falls back to the structural IR layout engine (A4 pages, wrapped paragraphs, headings, lists, quotes, code blocks, tables, thematic breaks), subsetted bundled Noto Sans fonts, save dialog; local relative PNG/JPEG images are embedded (alpha composited on white, caps), http/https/mailto links become clickable link annotations, and pages carry an `n / N` footer (toggleable via export options). Remote images are not fetched and image text does not wrap around.
- **DOCX export**: export the same documents as `.docx` via `craft-docx` + `craft-wordmodel` (headings via builtin styles, runs with bold/italic/strike, lists/quotes/code blocks, tables), from the tab/tree right-click menu ("Export as DOCX…") or command palette, with save dialog and atomic write.
- **PPTX export**: export the same documents as `.pptx` via `craft-pptx` (16:9 slides split on H1/H2 headings and size limits; title + body text shapes with styled runs, list prefixes, monospace code blocks, tables as table shapes; image placeholders), from the tab/tree right-click menu ("Export as PPTX…") or command palette, with save dialog and atomic write.
- **XLSX / CSV export**: export tables from documents as `.xlsx` (minimal valid workbook via zip + XML: one sheet per top-level table named after its heading, bold header row, inline-string cells, caps) or `.csv` (RFC 4180, UTF-8 BOM, CRLF, proper quoting, multiple tables separated by a blank line, no-table text fallback), from the tab/tree right-click menu or command palette, with save dialog and atomic write.
- **Optional Git sync (no auth required)**: opt-in sync via the system `git` CLI, configured from the command palette ("Sync: Configure Remote…", "Sync: Sync Now", "Sync: Show Status"). Local usage never requires accounts or authentication; remote authentication is delegated to the user's git credential helper/SSH agent when a remote needs it, and no credentials are stored by the app. Sync commits local changes, pulls with rebase (conflicts abort cleanly and are reported), and pushes (never force-pushes). Sync config stores only remote URL and optional branch.
- **File watching**: external changes trigger a debounced refresh — tree and palette refresh, unmodified open text tabs reload from disk, dirty tabs keep unsaved edits with a conflict notice, deleted files warn, preview/PDF caches invalidate and the active PDF reloads.
- **Languages**: UI available in English, Türkçe, and Deutsch; switch via the activity-bar language button (cycles) or command palette commands; persisted in config; default English.
- **Resizable panes**: draggable vertical dividers resize the sidebar and the editor/preview split; sizes are clamped and persisted in config.
- **Shortcuts**: Ctrl+S save, Ctrl+P palette, Ctrl+N new file, Ctrl+W close tab, Ctrl+Tab next tab, Ctrl+Shift+F search, Ctrl+B sidebar, Ctrl+E preview pane, Ctrl+Shift+T theme.
- **Welcome screen**: when no folder is open, show an "Open Folder" button using GPUI's native `App::prompt_for_paths` (no extra dialog crate).

## State, Concurrency, Errors, Edge Cases

- `AppShell` owns top-level state; child entities own local state. Per-tab editor state is retained while switching tabs.
- File I/O, parsing, search, and PDF rasterization run on the background executor; UI thread only updates entities.
- Cancellation: new searches stop the previous run; stale background results are ignored via request ids.
- Non-critical errors (unreadable file, permissions, delete failures) surface as short status-bar messages or inline warnings; no crashes. Fatal startup errors print and exit.
- Edge cases: binary file → "not text" notice; empty file; files > 2 MB open read-only with a notice; saving to a deleted/renamed path reports an error; the same file cannot be opened in two tabs (focus existing tab); PDF page bounds; paths with `..` rejected.
- Saving is atomic: write to a temporary file then rename. On failure the tab stays dirty and an error is shown.
- Window close with dirty tabs shows a warning modal; `QuitMode::LastWindowClosed`.
- Security: no `unsafe`; no script execution; no writes outside the workspace; no network calls except the optional GitHub Releases update check (which contacts only `api.github.com`/GitHub release downloads and can be disabled via config), local images/links, and explicit Git sync.

## Testing

- `notes-core` unit tests: workspace operations on temp dirs (create/rename/delete, atomic save, path traversal rejection), markdown→IR, HTML→IR (`script/style` dropped, unknown tags transparent), search (line results, binary skip), PDF argument/cache-key pure functions.
- `notes-app`: pure logic tests without a window (tab state/dirty, palette matching, keymap mapping, theme palettes); manual smoke tests on Linux Wayland/X11.
- Every milestone: `cargo fmt --check`, `cargo clippy -- -D warnings`, `cargo test`.

## Milestones

1. **M0**: workspace + two crate skeletons, `WorkspaceBackend`/`LocalFsBackend`, atomic save, core tests; app launches with an empty shell.
2. **M1**: file tree, tabs, multiline editor, Ctrl+S save, status bar, theme, shortcuts, welcome screen.
3. **M2**: shared IR, markdown parsing + live preview (debounced), HTML structural preview, local images.
4. **M3**: search panel, command palette, config persistence, unsaved-change modals, error messages.
5. **M4**: PDF viewing (`pdfinfo`/`pdftoppm`, page cache, zoom/page navigation, missing-tool message).
6. **M5**: edge cases, cross-platform checks, final polish.

## Implementation Notes (post-M5)

- Folder picker uses GPUI's native `App::prompt_for_paths` instead of `rfd`.
- Config JSON is hand-written (no serde dependency); malformed config falls back to defaults.
- `WorkspaceBackend` gained `search_cancellable` (cancellation returns empty results) and `list_files` (sorted relative paths, skipping `.git`/`target`).
- `PdfRenderer` lives in `notes-core::pdf`: `page_count` via `pdfinfo`, `render_page` via `pdftoppm`, FNV-1a cache keys over absolute path + mtime + page + clamped DPI, atomic PNG rename, DPI clamped to 50–600 (default 150).
- `Editor` supports a read-only mode; files over 2 MiB (up to a 16 MiB hard limit) open read-only with a status notice.
- Save checks that the target still exists and reports an error for externally deleted/renamed files instead of recreating them.
- Markdown parsing is debounced (150 ms) on the background executor; HTML is parsed when opened. Search debounce is 200 ms; palette results are capped at 50 rows.
- Preview link clicks show the URL in the status bar; PDF page/zoom controls are mouse-driven toolbar buttons.
- External links are not opened in a browser; remote images are never fetched.
- `unicode-segmentation` is used for editor cursor movement; no other extra GUI crates were added.

