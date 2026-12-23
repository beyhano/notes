# Notes

Notes is a local, file-based desktop note-taking application built with Rust and GPUI. Open a folder as a workspace and edit real `.md`, `.markdown`, `.txt`, and other text files directly on disk — no database, account, or network connection is required.

## Features

- Folder workspace with a lazy file tree; create, rename, duplicate, reveal, and delete files/folders from the right-click context menu (or Ctrl/Cmd+N for a new file). Only readable/supported files are listed — binary, archive, image, media, and executable files are hidden, while PDFs remain visible for preview.
- Draggable dividers to resize the sidebar and the Markdown editor/preview split; pane sizes are persisted in the config file.
- Markdown formatting toolbar and editor shortcuts for bold, italic, strikethrough, inline code, headings, lists, tasks, quotes, code blocks, and links; changes show immediately in the live preview.
- File-tree multi-select (Ctrl/Cmd+click, Shift+click) and right-click context menus with Open, New File/Folder, Rename, Duplicate, Copy Path/Name/Paths, Refresh, Reveal in File Manager, and Delete.
- Tab right-click menus for Close, Close Others, Close All, and Copy Path/Name; editor right-click menus for Cut, Copy, Paste, Select All, and Markdown formatting actions (with bulk unsaved-changes prompts when closing multiple dirty tabs).
- Tabs with dirty indicators and unsaved-changes prompts on tab close and window close.
- Multiline text editor with cursor/selection movement, clipboard support, undo/redo, and basic Markdown syntax highlighting.
- Live Markdown preview split view with debounced parsing and local image support.
- Static HTML structural preview (scripts and external resources are not loaded or executed).
- PDF viewing through Poppler (`pdfinfo`/`pdftoppm`) with page navigation, zoom presets, and a rendered-page cache.
- Workspace search with line results, debounce, background execution, and stale-result cancellation.
- Command palette with file matching, navigation commands, and keyboard support.
- Light and dark themes, persisted preferences, and distraction-free status bar feedback.
- English, Türkçe, and Deutsch UI languages: cycle the EN/TR/DE language button at the bottom of the activity bar, or choose a language directly from the command palette (`Language: English`, `Language: Türkçe`, `Language: Deutsch`). The selected language is persisted in the config file.
- Large text files over 2 MB open read-only up to a 16 MB hard limit.
- Atomic saves; saves to externally deleted or renamed files report an error instead of recreating them.

## Requirements

- Rust toolchain with Cargo (project uses the Rust 2024 edition; a recent stable toolchain is recommended).
- Linux desktop build dependencies required by GPUI (the `gpui_platform` dependency enables Wayland and X11).
- `poppler-utils` for PDF viewing (`pdfinfo` and `pdftoppm` must be available on `PATH`).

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
  notes-core/   Core storage, workspace safety, Markdown/HTML parsing, PDF rasterization helpers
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
- PDF rendering requires Poppler; missing `pdfinfo`/`pdftoppm` shows an explanatory error and install hint.
- Files larger than 2 MB open read-only, with a hard limit of 16 MB; larger or binary files show an error.
- No file watching; refresh operations are manual through workspace interactions.
- No WYSIWYG Markdown editing; the editor remains plain text with line-based highlighting.
