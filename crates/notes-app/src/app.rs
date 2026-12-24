//! Top-level application shell entity.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::TryRecvError;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui::prelude::*;
use gpui::{
    App, ClickEvent, ClipboardItem, Context, CursorStyle, DispatchPhase, Div, Entity, FocusHandle,
    Focusable, FontWeight, HighlightStyle, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PathPromptOptions, Pixels, Point, Render, Rgba, SharedString,
    Stateful, StyledText, Subscription, Window, canvas, div, px,
};
use notes_core::{
    Block, CoreError, Document, ExportOptions, GitSync, Inline, SearchHit, SyncStatus, Workspace,
    convert_office_to_pdf, document_to_csv, document_to_docx, document_to_pdf_with_options,
    document_to_pptx, document_to_xlsx, parse_csv, parse_docx, parse_html, parse_markdown,
    parse_pptx, parse_xlsx_with_region, xlsx_region_for_language,
};

use crate::config::{
    Config, DEFAULT_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH, MIN_SIDEBAR_WIDTH, clamp_preview_ratio,
    clamp_sidebar_width,
};
use crate::context_menu::{self, ContextAction, ContextMenuState, ContextTarget};
use crate::editor::{Editor, EditorEvent, EditorSyntax, PromptInput};
use crate::format::FormatAction;
use crate::i18n::{Language, TextKey, tr, tr_args};
use crate::keymap::{
    CancelPrompt, CloseContextMenu, CloseTab, FocusSearch, NewFile, NextTab, OpenFolder,
    OpenPalette, PaletteDown, PaletteUp, PrevTab, Save, SubmitPrompt, TogglePreview, ToggleSidebar,
    ToggleTheme,
};
use crate::palette::{self, MAX_PALETTE_ITEMS, PaletteAction, PaletteItem};
use crate::pdf_view::{PdfView, PdfViewEvent};
use crate::preview::{
    PARSE_DEBOUNCE_MS, Preview, PreviewEvent, content_needs_parse, is_current_generation,
};
use crate::search_ui::{SEARCH_DEBOUNCE_MS, highlight_ranges, search_summary};
use crate::tabs::{self, FileKind, Tab};
use crate::theme::{Theme, ThemeKind};
use crate::tree::{FileTree, FileTreeEvent};
use crate::watcher::{self, DiskRead, EditAction, FsEventKind, PathEvent, WorkspaceWatcher};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SidebarView {
    Files,
    Search,
}

const ACTIVITY_BAR_WIDTH: f32 = 44.0;
const WATCH_POLL_MS: u64 = 300;
const MAIN_MIN_WIDTH: f32 = 320.0;
const DIVIDER_WIDTH: f32 = 5.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaneDragKind {
    Sidebar,
    Preview,
}

#[derive(Clone, Copy, Debug)]
struct PaneDrag {
    kind: PaneDragKind,
    start_x: Pixels,
    start_value: f32,
    available_width: f32,
}

fn max_sidebar_width(viewport_width: f32) -> f32 {
    if !viewport_width.is_finite() {
        return MAX_SIDEBAR_WIDTH;
    }
    let available = viewport_width - ACTIVITY_BAR_WIDTH - MAIN_MIN_WIDTH - DIVIDER_WIDTH;
    available.clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH)
}

fn effective_sidebar_width(width: f32, viewport_width: f32) -> f32 {
    let upper = max_sidebar_width(viewport_width);
    let width = if width.is_finite() {
        width
    } else {
        DEFAULT_SIDEBAR_WIDTH
    };
    width.clamp(MIN_SIDEBAR_WIDTH, upper)
}

fn preview_split_width(viewport_width: f32, sidebar_visible: bool, sidebar_width: f32) -> f32 {
    let mut width = viewport_width - ACTIVITY_BAR_WIDTH;
    if sidebar_visible {
        width -= effective_sidebar_width(sidebar_width, viewport_width) + DIVIDER_WIDTH;
    }
    (width - DIVIDER_WIDTH).max(1.0)
}

fn apply_sidebar_drag(start_width: f32, delta_x: f32, max_width: f32) -> f32 {
    let start = if start_width.is_finite() {
        start_width
    } else {
        DEFAULT_SIDEBAR_WIDTH
    };
    let candidate = start + delta_x;
    if !candidate.is_finite() {
        return clamp_sidebar_width(start);
    }
    let upper = if max_width.is_finite() {
        max_width.clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH)
    } else {
        MAX_SIDEBAR_WIDTH
    };
    candidate.clamp(MIN_SIDEBAR_WIDTH, upper)
}

fn apply_preview_drag(start_ratio: f32, delta_x: f32, available_width: f32) -> f32 {
    let start = clamp_preview_ratio(start_ratio);
    if !delta_x.is_finite() || !available_width.is_finite() || available_width <= 0.0 {
        return start;
    }
    clamp_preview_ratio(start + delta_x / available_width)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct OfficeVisualState {
    /// Workspace-relative source document path.
    source: PathBuf,
    /// Absolute cached PDF produced by the bundled Office renderer.
    pdf_path: PathBuf,
}

fn office_visual_tab_matches(kind: FileKind, tab_path: &Path, source: Option<&Path>) -> bool {
    matches!(kind, FileKind::Docx | FileKind::Xlsx | FileKind::Pptx) && source == Some(tab_path)
}

fn supports_office_visual_preview(kind: FileKind) -> bool {
    matches!(kind, FileKind::Docx | FileKind::Xlsx | FileKind::Pptx)
}

fn pdf_export_uses_office_conversion(kind: FileKind, format: ExportFormat) -> bool {
    format == ExportFormat::Pdf && supports_office_visual_preview(kind)
}

fn is_valid_pdf_bytes(bytes: &[u8]) -> bool {
    !bytes.is_empty() && bytes.starts_with(b"%PDF-")
}

fn converted_office_pdf_bytes(source_abs: &Path, cache_root: &Path) -> Option<Vec<u8>> {
    let pdf_path = convert_office_to_pdf(source_abs, cache_root).ok()?;
    let bytes = std::fs::read(&pdf_path).ok()?;
    is_valid_pdf_bytes(&bytes).then_some(bytes)
}

fn should_start_office_conversion(
    kind: FileKind,
    tab_path: &Path,
    active_source: Option<&Path>,
    pending: Option<&Path>,
    failed: Option<&Path>,
) -> bool {
    supports_office_visual_preview(kind)
        && active_source != Some(tab_path)
        && pending != Some(tab_path)
        && failed != Some(tab_path)
}

#[derive(Clone, Debug)]
enum Modal {
    NewFile {
        dir: PathBuf,
    },
    NewFolder {
        dir: PathBuf,
    },
    Rename {
        path: PathBuf,
    },
    DeleteConfirm {
        paths: Vec<PathBuf>,
    },
    UnsavedCloseTab {
        path: PathBuf,
    },
    UnsavedBulkClose {
        paths: Vec<PathBuf>,
    },
    UnsavedQuit,
    DeletePdfPage {
        path: PathBuf,
        page: usize,
    },
    PdfNote {
        path: PathBuf,
        page: usize,
        x: f32,
        y: f32,
    },
    PdfText {
        path: PathBuf,
        page: usize,
        x: f32,
        y: f32,
    },
    SyncRemote,
}

pub struct AppShell {
    workspace: Option<Workspace>,
    tree: Entity<FileTree>,
    tabs: Vec<Tab>,
    active_tab: Option<usize>,
    editors: HashMap<PathBuf, Entity<Editor>>,
    editor_subscriptions: HashMap<PathBuf, Subscription>,
    saved_contents: HashMap<PathBuf, String>,
    preview: Entity<Preview>,
    pdf_view: Entity<PdfView>,
    preview_generation: u64,
    preview_path: Option<PathBuf>,
    office_visual: Option<OfficeVisualState>,
    office_visual_pending: Option<PathBuf>,
    office_visual_unavailable: Option<PathBuf>,
    office_visual_generation: u64,
    markdown_requested: HashMap<PathBuf, String>,
    markdown_documents: HashMap<PathBuf, (String, Document)>,
    html_cache: HashMap<PathBuf, Result<Document, String>>,
    theme_kind: ThemeKind,
    theme: Theme,
    language: Language,
    config: Config,
    update_available: Option<notes_core::AvailableUpdate>,
    update_checking: bool,
    update_installing: bool,
    sidebar_visible: bool,
    sidebar_width: f32,
    sidebar_view: SidebarView,
    preview_visible: bool,
    preview_ratio: f32,
    drag: Option<PaneDrag>,
    search_input: Entity<PromptInput>,
    search_query: String,
    search_results: Vec<SearchHit>,
    search_searching: bool,
    search_generation: u64,
    search_cancel: Arc<AtomicBool>,
    palette_input: Option<Entity<PromptInput>>,
    palette_subscription: Option<Subscription>,
    palette_query: String,
    palette_items: Vec<PaletteItem>,
    palette_selected: usize,
    palette_files: Vec<PathBuf>,
    status_message: Option<String>,
    last_error: Option<String>,
    pdf_error: Option<String>,
    modal: Option<Modal>,
    context_menu: Option<ContextMenuState>,
    prompt_input: Option<Entity<PromptInput>>,
    allow_close: bool,
    focus_handle: FocusHandle,
    watcher: Option<WorkspaceWatcher>,
    watcher_generation: u64,
    _subscriptions: Vec<Subscription>,
}

impl Focusable for AppShell {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl AppShell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let config = Config::load();
        let theme = Theme::for_kind(config.theme);
        let language = config.language;
        let tree = cx.new(|_| FileTree::new(theme, language));
        let tree_subscription = cx.subscribe_in(
            &tree,
            window,
            |this, _tree, event: &FileTreeEvent, window, cx| {
                this.on_tree_event(event, window, cx);
            },
        );
        let preview = cx.new(|cx| Preview::new(theme, language, cx));
        let pdf_view = cx.new(|cx| PdfView::new(theme, language, cx));
        let preview_subscription = cx.subscribe_in(
            &preview,
            window,
            |this, _preview, event: &PreviewEvent, _window, cx| match event {
                PreviewEvent::LinkClicked(url) => {
                    this.last_error = None;
                    this.status_message =
                        Some(tr_args(this.language, TextKey::StatusLink, &[url.as_str()]));
                    cx.notify();
                }
            },
        );
        let pdf_subscription = cx.subscribe_in(
            &pdf_view,
            window,
            |this, pdf_view, event: &PdfViewEvent, window, cx| match event {
                PdfViewEvent::Error(message) => {
                    let visual_source = this
                        .office_visual
                        .as_ref()
                        .map(|visual| visual.source.clone())
                        .filter(|source| this.active_path().as_deref() == Some(source.as_path()));
                    if let Some(source) = visual_source {
                        this.reset_office_visual();
                        this.office_visual_unavailable = Some(source);
                        cx.notify();
                        return;
                    }
                    this.pdf_error = Some(message.clone());
                    this.last_error = Some(message.clone());
                    cx.notify();
                }
                PdfViewEvent::Loaded { .. } | PdfViewEvent::Cleared => {
                    if let Some(pdf_error) = this.pdf_error.take()
                        && this.last_error.as_deref() == Some(pdf_error.as_str())
                    {
                        this.last_error = None;
                    }
                    cx.notify();
                }
                PdfViewEvent::RequestDeletePage { path, page } => {
                    if pdf_view.read(cx).is_read_only() {
                        return;
                    }
                    if this.modal.is_none() && this.palette_input.is_none() {
                        this.open_confirm_modal(
                            Modal::DeletePdfPage {
                                path: path.clone(),
                                page: *page,
                            },
                            window,
                            cx,
                        );
                    }
                }
                PdfViewEvent::RequestMerge { path } => {
                    if pdf_view.read(cx).is_read_only() {
                        return;
                    }
                    if this.modal.is_none() && this.palette_input.is_none() {
                        this.open_pdf_merge_dialog(path.clone(), window, cx);
                    }
                }
                PdfViewEvent::RequestNote { path, page, x, y } => {
                    if pdf_view.read(cx).is_read_only() {
                        return;
                    }
                    if this.modal.is_none() && this.palette_input.is_none() {
                        this.open_text_modal(
                            Modal::PdfNote {
                                path: path.clone(),
                                page: *page,
                                x: *x,
                                y: *y,
                            },
                            "",
                            window,
                            cx,
                        );
                    }
                }
                PdfViewEvent::RequestText { path, page, x, y } => {
                    if pdf_view.read(cx).is_read_only() {
                        return;
                    }
                    if this.modal.is_none() && this.palette_input.is_none() {
                        this.open_text_modal(
                            Modal::PdfText {
                                path: path.clone(),
                                page: *page,
                                x: *x,
                                y: *y,
                            },
                            "",
                            window,
                            cx,
                        );
                    }
                }
                PdfViewEvent::Edited(message) => {
                    if pdf_view.read(cx).is_read_only() {
                        return;
                    }
                    this.pdf_error = None;
                    this.last_error = None;
                    this.status_message = Some(message.clone());
                    cx.notify();
                }
            },
        );

        let search_input = cx.new(|cx| PromptInput::new("", theme, cx));
        let search_subscription =
            cx.observe_in(&search_input, window, |this, input, _window, cx| {
                this.on_search_input_changed(&input, cx);
            });

        let weak_shell = cx.weak_entity();
        window.on_window_should_close(cx, move |window, cx| {
            weak_shell
                .update(cx, |shell, cx| shell.should_close_window(window, cx))
                .unwrap_or(true)
        });

        let focus_handle = cx.focus_handle();
        let sidebar_width = clamp_sidebar_width(config.sidebar_width);
        let preview_ratio = clamp_preview_ratio(config.preview_ratio);
        let mut shell = Self {
            workspace: None,
            tree,
            tabs: Vec::new(),
            active_tab: None,
            editors: HashMap::new(),
            editor_subscriptions: HashMap::new(),
            saved_contents: HashMap::new(),
            preview,
            pdf_view,
            preview_generation: 0,
            preview_path: None,
            office_visual: None,
            office_visual_pending: None,
            office_visual_unavailable: None,
            office_visual_generation: 0,
            markdown_requested: HashMap::new(),
            markdown_documents: HashMap::new(),
            html_cache: HashMap::new(),
            theme_kind: config.theme,
            theme,
            language,
            config,
            update_available: None,
            update_checking: false,
            update_installing: false,
            sidebar_visible: true,
            sidebar_width,
            sidebar_view: SidebarView::Files,
            preview_visible: true,
            preview_ratio,
            drag: None,
            search_input,
            search_query: String::new(),
            search_results: Vec::new(),
            search_searching: false,
            search_generation: 0,
            search_cancel: Arc::new(AtomicBool::new(false)),
            palette_input: None,
            palette_subscription: None,
            palette_query: String::new(),
            palette_items: Vec::new(),
            palette_selected: 0,
            palette_files: Vec::new(),
            status_message: None,
            last_error: None,
            pdf_error: None,
            modal: None,
            context_menu: None,
            prompt_input: None,
            allow_close: false,
            focus_handle,
            watcher: None,
            watcher_generation: 0,
            _subscriptions: vec![
                tree_subscription,
                preview_subscription,
                pdf_subscription,
                search_subscription,
            ],
        };

        if let Some(folder) = shell.config.last_folder.clone() {
            if folder.is_dir() {
                shell.open_workspace(folder, window, cx);
            } else {
                shell.status_message = Some(tr_args(
                    language,
                    TextKey::StatusLastFolderNotFound,
                    &[&folder.display().to_string()],
                ));
            }
        }

        if shell.config.update_check_on_startup
            && !cfg!(test)
            && std::env::var_os("NOTES_DISABLE_UPDATE_CHECK").is_none()
        {
            shell.start_update_check(window, cx, false);
        }

        window.focus(&shell.focus_handle, cx);
        shell
    }

    fn open_workspace(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace = Some(Workspace::new(root.clone()));
        if let Some(workspace) = self.workspace.as_ref() {
            self.tree
                .update(cx, |tree, cx| tree.set_workspace(workspace, cx));
        }
        self.refresh_palette_files();
        self.tabs.clear();
        self.active_tab = None;
        self.editors.clear();
        self.editor_subscriptions.clear();
        self.saved_contents.clear();
        self.markdown_requested.clear();
        self.markdown_documents.clear();
        self.html_cache.clear();
        self.reset_office_visual();
        self.office_visual_unavailable = None;
        self.reset_preview(cx);
        self.clear_pdf_view(cx);
        self.modal = None;
        self.context_menu = None;
        self.prompt_input = None;
        self.drag = None;
        self.allow_close = false;
        self.sidebar_visible = true;
        self.sidebar_view = SidebarView::Files;
        self.palette_input = None;
        self.palette_subscription = None;
        self.palette_query.clear();
        self.palette_items.clear();
        self.palette_selected = 0;
        self.search_cancel.store(true, Ordering::Relaxed);
        self.search_cancel = Arc::new(AtomicBool::new(false));
        self.search_generation = self.search_generation.wrapping_add(1);
        self.search_query.clear();
        self.search_results.clear();
        self.search_searching = false;
        self.search_input
            .update(cx, |input, cx| input.clear(window, cx));
        self.last_error = None;
        self.pdf_error = None;
        self.status_message = Some(tr_args(
            self.language,
            TextKey::StatusOpened,
            &[&root.display().to_string()],
        ));
        self.start_workspace_watcher(root.clone(), window, cx);
        self.config.last_folder = Some(root);
        self.config.theme = self.theme_kind;
        if let Err(err) = self.config.save() {
            self.last_error = Some(tr_args(
                self.language,
                TextKey::CouldNotSaveConfig,
                &[&err.to_string()],
            ));
        }

        window.focus(&self.focus_handle, cx);
        cx.activate(true);
        cx.notify();
    }

    fn on_tree_event(
        &mut self,
        event: &FileTreeEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            FileTreeEvent::OpenFile(path) => {
                self.open_file(path.clone(), window, cx);
            }
            FileTreeEvent::ToggleDir(path) => {
                if let Some(workspace) = self.workspace.as_ref() {
                    self.tree
                        .update(cx, |tree, cx| tree.toggle_dir(path, workspace, cx));
                }
            }
            FileTreeEvent::ContextMenu {
                position,
                selection,
                primary,
                is_dir,
            } => {
                self.open_tree_context_menu(
                    *position,
                    selection.clone(),
                    primary.clone(),
                    *is_dir,
                    window,
                    cx,
                );
            }
            FileTreeEvent::Error(message) => {
                self.last_error = Some(message.clone());
                cx.notify();
            }
        }
    }

    fn open_tree_context_menu(
        &mut self,
        position: Point<Pixels>,
        selection: Vec<PathBuf>,
        primary: PathBuf,
        is_dir: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal.is_some() || self.palette_input.is_some() {
            return;
        }
        if let Some(existing) = self.context_menu.as_ref() {
            let viewport_width = window.viewport_size().width.as_f32();
            let viewport_height = window.viewport_size().height.as_f32();
            let existing_position = context_menu::clamped_menu_position(
                existing.position,
                existing.items.len(),
                viewport_width,
                viewport_height,
            );
            let (width, height) = context_menu::estimated_menu_size(existing.items.len());
            let x = position.x.as_f32();
            let y = position.y.as_f32();
            if x >= existing_position.x.as_f32()
                && x <= existing_position.x.as_f32() + width
                && y >= existing_position.y.as_f32()
                && y <= existing_position.y.as_f32() + height
            {
                return;
            }
        }
        let target = ContextTarget::Tree {
            selection,
            primary,
            is_dir,
        };
        let items = context_menu::items_for_target(self.language, &target);
        self.context_menu = Some(ContextMenuState {
            position,
            items,
            target,
        });
        cx.notify();
    }

    fn open_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.tabs.iter().position(|tab| tab.path == path) {
            self.active_tab = Some(index);
            let selected = path.clone();
            self.tree
                .update(cx, |tree, cx| tree.set_selected(Some(selected), cx));
            self.reset_office_visual_for_navigation(cx);
            self.update_preview_for_active_tab(cx);
            self.restore_focus(window, cx);
            cx.notify();
            return;
        }

        let kind = FileKind::from_path(&path);
        let editable = matches!(kind, FileKind::Markdown | FileKind::Plain);
        let mut read_only = false;
        let content = if editable {
            let Some(workspace) = self.workspace.as_ref() else {
                self.last_error =
                    Some(tr(self.language, TextKey::OpenFolderBeforeOpening).to_string());
                cx.notify();
                return;
            };
            match workspace.read(&path) {
                Ok(content) => content,
                Err(CoreError::TooLarge(_)) => match workspace.read_large(&path) {
                    Ok(content) => {
                        read_only = true;
                        content
                    }
                    Err(err) => {
                        self.last_error = Some(open_error_message(self.language, &path, &err));
                        cx.notify();
                        return;
                    }
                },
                Err(err) => {
                    self.last_error = Some(open_error_message(self.language, &path, &err));
                    cx.notify();
                    return;
                }
            }
        } else {
            String::new()
        };
        if read_only {
            let name = display_name(&path);
            self.status_message = Some(tr_args(self.language, TextKey::OpenedReadOnly, &[&name]));
        }

        tabs::open_file(&mut self.tabs, &mut self.active_tab, path.clone());
        self.tree
            .update(cx, |tree, cx| tree.set_selected(Some(path.clone()), cx));

        if editable {
            let syntax = if kind == FileKind::Markdown {
                EditorSyntax::Markdown
            } else {
                EditorSyntax::Plain
            };
            let theme = self.theme;
            let editor = cx.new(|cx| {
                if read_only {
                    Editor::new_read_only(content.clone(), syntax, theme, cx)
                } else {
                    Editor::new(content.clone(), syntax, theme, cx)
                }
            });
            let subscription = cx.subscribe_in(
                &editor,
                window,
                |this, editor: &Entity<Editor>, event: &EditorEvent, _window, cx| match event {
                    EditorEvent::Changed => this.on_editor_changed(editor, cx),
                    EditorEvent::ContextMenu(position) => {
                        this.open_editor_context_menu(*position, editor, cx);
                    }
                },
            );
            self.editors.insert(path.clone(), editor);
            self.editor_subscriptions.insert(path.clone(), subscription);
            self.saved_contents.insert(path, content);
        }

        self.last_error = None;
        self.reset_office_visual_for_navigation(cx);
        self.update_preview_for_active_tab(cx);
        self.restore_focus(window, cx);
        cx.notify();
    }

    fn on_editor_changed(&mut self, editor: &Entity<Editor>, cx: &mut Context<Self>) {
        let (content, read_only) = {
            let editor = editor.read(cx);
            (editor.content().to_string(), editor.is_read_only())
        };
        let Some(path) = self
            .editors
            .iter()
            .find_map(|(path, candidate)| (candidate == editor).then(|| path.clone()))
        else {
            return;
        };
        if read_only {
            if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.path == path)
                && tab.dirty
            {
                tab.dirty = false;
            }
            cx.notify();
            return;
        }
        let dirty = self.saved_contents.get(&path).map(String::as_str) != Some(content.as_str());
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.path == path)
            && tab.dirty != dirty
        {
            tab.dirty = dirty;
        }
        self.handle_markdown_edit(&path, &content, cx);
        cx.notify();
    }

    fn workspace_root(&self) -> Option<PathBuf> {
        self.workspace
            .as_ref()
            .map(|workspace| workspace.root().to_path_buf())
    }

    fn reset_preview(&mut self, cx: &mut Context<Self>) {
        self.preview_generation = self.preview_generation.wrapping_add(1);
        self.preview_path = None;
        self.preview.update(cx, |preview, cx| preview.clear(cx));
    }

    fn reset_office_visual(&mut self) {
        self.office_visual_generation = self.office_visual_generation.wrapping_add(1);
        self.office_visual = None;
        self.office_visual_pending = None;
    }

    fn reset_office_visual_for_navigation(&mut self, cx: &mut Context<Self>) {
        self.reset_office_visual();
        self.office_visual_unavailable = None;
        self.clear_pdf_view(cx);
    }

    fn start_office_visual_conversion(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let kind = FileKind::from_path(&path);
        if !should_start_office_conversion(
            kind,
            &path,
            self.office_visual
                .as_ref()
                .map(|visual| visual.source.as_path()),
            self.office_visual_pending.as_deref(),
            self.office_visual_unavailable.as_deref(),
        ) {
            return;
        }
        let Some(root) = self.workspace_root() else {
            return;
        };
        self.office_visual_unavailable = None;
        self.office_visual_generation = self.office_visual_generation.wrapping_add(1);
        let generation = self.office_visual_generation;
        self.office_visual_pending = Some(path.clone());
        let source_abs = root.join(&path);
        let cache_root = std::env::temp_dir().join("notes-office-preview");
        let request_path = path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { convert_office_to_pdf(&source_abs, &cache_root) })
                .await;
            this.update(cx, move |this, cx| {
                if generation != this.office_visual_generation {
                    return;
                }
                if this.active_path().as_deref() != Some(request_path.as_path()) {
                    return;
                }
                if this.office_visual_pending.as_deref() == Some(request_path.as_path()) {
                    this.office_visual_pending = None;
                }
                match result {
                    Ok(pdf_path) => {
                        this.office_visual_unavailable = None;
                        this.office_visual = Some(OfficeVisualState {
                            source: request_path.clone(),
                            pdf_path: pdf_path.clone(),
                        });
                        this.pdf_error = None;
                        this.pdf_view
                            .update(cx, |view, cx| view.load_absolute_readonly(pdf_path, cx));
                    }
                    Err(_) => {
                        this.office_visual = None;
                        this.office_visual_unavailable = Some(request_path);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn handle_markdown_edit(&mut self, path: &Path, content: &str, cx: &mut Context<Self>) {
        let is_active_markdown = self
            .active_tab
            .and_then(|index| self.tabs.get(index))
            .is_some_and(|tab| tab.path == path && tab.kind == FileKind::Markdown);
        if !is_active_markdown {
            return;
        }
        let last_requested = self.markdown_requested.get(path).map(String::as_str);
        if !content_needs_parse(last_requested, content) {
            return;
        }
        self.markdown_requested
            .insert(path.to_path_buf(), content.to_string());
        if let Some((cached_content, document)) = self.markdown_documents.get(path).cloned()
            && cached_content == content
        {
            let Some(root) = self.workspace_root() else {
                return;
            };
            self.preview_generation = self.preview_generation.wrapping_add(1);
            self.preview_path = Some(path.to_path_buf());
            self.preview.update(cx, |preview, cx| {
                preview.set_document(document, path.to_path_buf(), root, cx);
            });
            self.last_error = None;
            return;
        }
        self.spawn_markdown_parse(path.to_path_buf(), content.to_string(), true, cx);
    }

    fn spawn_markdown_parse(
        &mut self,
        path: PathBuf,
        content: String,
        debounce: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.workspace_root() else {
            return;
        };
        self.preview_generation = self.preview_generation.wrapping_add(1);
        let generation = self.preview_generation;
        cx.spawn(async move |this, cx| {
            if debounce {
                cx.background_executor()
                    .timer(Duration::from_millis(PARSE_DEBOUNCE_MS))
                    .await;
            }
            let content_for_parse = content.clone();
            let result = cx
                .background_executor()
                .spawn(async move { parse_markdown(&content_for_parse) })
                .await;
            let request_path = path.clone();
            let request_content = content;
            this.update(cx, move |this, cx| {
                if !is_current_generation(generation, this.preview_generation) {
                    return;
                }
                if this.active_path().as_deref() != Some(request_path.as_path()) {
                    return;
                }
                let current_content = this
                    .editors
                    .get(&request_path)
                    .map(|editor| editor.read(cx).content().to_string());
                if current_content.as_deref() != Some(request_content.as_str()) {
                    return;
                }
                match result {
                    Ok(document) => {
                        this.markdown_documents.insert(
                            request_path.clone(),
                            (request_content.clone(), document.clone()),
                        );
                        this.preview.update(cx, |preview, cx| {
                            preview.set_document(document, request_path.clone(), root, cx);
                        });
                        this.preview_path = Some(request_path);
                        this.last_error = None;
                    }
                    Err(err) => {
                        let path_text = request_path.display().to_string();
                        let error_text = err.to_string();
                        let message = tr_args(
                            this.language,
                            TextKey::CouldNotParseFile,
                            &[&path_text, &error_text],
                        );
                        this.preview.update(cx, |preview, cx| {
                            preview.set_error(message.clone(), request_path.clone(), root, cx);
                        });
                        this.preview_path = Some(request_path);
                        this.last_error = Some(message);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn clear_pdf_view(&self, cx: &mut Context<Self>) {
        self.pdf_view.update(cx, |pdf_view, cx| pdf_view.clear(cx));
    }

    fn update_preview_for_active_tab(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.workspace_root() else {
            self.reset_office_visual();
            self.reset_preview(cx);
            self.clear_pdf_view(cx);
            return;
        };
        let Some(tab) = self
            .active_tab
            .and_then(|index| self.tabs.get(index))
            .cloned()
        else {
            self.reset_office_visual();
            self.reset_preview(cx);
            self.clear_pdf_view(cx);
            return;
        };
        match tab.kind {
            FileKind::Markdown => {
                self.reset_office_visual();
                self.clear_pdf_view(cx);
                let Some(editor) = self.editors.get(&tab.path).cloned() else {
                    self.reset_preview(cx);
                    return;
                };
                let content = editor.read(cx).content().to_string();
                if let Some((cached_content, document)) =
                    self.markdown_documents.get(&tab.path).cloned()
                    && cached_content == content
                {
                    self.preview_generation = self.preview_generation.wrapping_add(1);
                    self.markdown_requested.insert(tab.path.clone(), content);
                    self.preview_path = Some(tab.path.clone());
                    self.preview.update(cx, |preview, cx| {
                        preview.set_document(document, tab.path.clone(), root, cx);
                    });
                    self.last_error = None;
                    cx.notify();
                    return;
                }
                if self.preview_path.as_deref() != Some(tab.path.as_path()) {
                    self.preview_generation = self.preview_generation.wrapping_add(1);
                    self.preview_path = Some(tab.path.clone());
                    self.preview.update(cx, |preview, cx| preview.clear(cx));
                }
                self.markdown_requested
                    .insert(tab.path.clone(), content.clone());
                self.spawn_markdown_parse(tab.path.clone(), content, false, cx);
                cx.notify();
            }
            FileKind::Html => {
                self.reset_office_visual();
                self.clear_pdf_view(cx);
                self.load_html_preview(tab.path.clone(), cx);
            }
            FileKind::Docx | FileKind::Xlsx | FileKind::Pptx => {
                let visual_active = office_visual_tab_matches(
                    tab.kind,
                    &tab.path,
                    self.office_visual
                        .as_ref()
                        .map(|visual| visual.source.as_path()),
                );
                let visual_pending =
                    self.office_visual_pending.as_deref() == Some(tab.path.as_path());
                let visual_failed =
                    self.office_visual_unavailable.as_deref() == Some(tab.path.as_path());
                if !visual_active && !visual_pending && !visual_failed {
                    self.reset_office_visual();
                    self.office_visual_unavailable = None;
                    self.clear_pdf_view(cx);
                }
                self.load_office_preview(tab.path.clone(), tab.kind, cx);
                self.start_office_visual_conversion(tab.path.clone(), cx);
            }
            FileKind::Csv => {
                self.reset_office_visual();
                self.clear_pdf_view(cx);
                self.load_office_preview(tab.path.clone(), tab.kind, cx);
            }
            FileKind::Pdf => {
                self.reset_office_visual();
                self.reset_preview(cx);
                self.pdf_view.update(cx, |pdf_view, cx| {
                    pdf_view.load(tab.path.clone(), root, cx);
                });
                cx.notify();
            }
            FileKind::Plain => {
                self.reset_office_visual();
                self.reset_preview(cx);
                self.clear_pdf_view(cx);
                cx.notify();
            }
        }
    }

    fn load_html_preview(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(root) = self.workspace_root() else {
            self.reset_preview(cx);
            return;
        };
        self.preview_generation = self.preview_generation.wrapping_add(1);
        let cached = self.html_cache.get(&path).cloned();
        let result = match cached {
            Some(result) => result,
            None => {
                let result = match self.workspace.as_ref() {
                    Some(workspace) => match workspace.read(&path) {
                        Ok(content) => parse_html(&content).map_err(|err| {
                            let path_text = path.display().to_string();
                            let error_text = err.to_string();
                            tr_args(
                                self.language,
                                TextKey::CouldNotParseFile,
                                &[&path_text, &error_text],
                            )
                        }),
                        Err(err) => Err(open_error_message(self.language, &path, &err)),
                    },
                    None => Err(tr(self.language, TextKey::NoFolderIsOpen).to_string()),
                };
                self.html_cache.insert(path.clone(), result.clone());
                result
            }
        };
        self.preview_path = Some(path.clone());
        match result {
            Ok(document) => {
                self.preview.update(cx, |preview, cx| {
                    preview.set_document(document, path, root, cx);
                });
                self.last_error = None;
            }
            Err(message) => {
                self.last_error = Some(message.clone());
                self.preview.update(cx, |preview, cx| {
                    preview.set_error(message, path, root, cx);
                });
            }
        }
        cx.notify();
    }

    fn load_office_preview(&mut self, path: PathBuf, kind: FileKind, cx: &mut Context<Self>) {
        let Some(root) = self.workspace_root() else {
            self.reset_preview(cx);
            return;
        };
        self.preview_generation = self.preview_generation.wrapping_add(1);
        let cached = self.html_cache.get(&path).cloned();
        let result = match cached {
            Some(result) => result,
            None => {
                let result = match self.workspace.as_ref() {
                    Some(workspace) => match workspace.read_bytes(&path) {
                        Ok(bytes) => {
                            let parsed = match kind {
                                FileKind::Docx => parse_docx(&bytes),
                                FileKind::Xlsx => parse_xlsx_with_region(
                                    &bytes,
                                    xlsx_region_for_language(self.language.code()),
                                ),
                                FileKind::Pptx => parse_pptx(&bytes),
                                FileKind::Csv => parse_csv(&bytes),
                                _ => return,
                            };
                            parsed.map_err(|err| {
                                let path_text = path.display().to_string();
                                let error_text = err.to_string();
                                tr_args(
                                    self.language,
                                    TextKey::CouldNotParseFile,
                                    &[&path_text, &error_text],
                                )
                            })
                        }
                        Err(err) => Err(open_error_message(self.language, &path, &err)),
                    },
                    None => Err(tr(self.language, TextKey::NoFolderIsOpen).to_string()),
                };
                self.html_cache.insert(path.clone(), result.clone());
                result
            }
        };
        self.preview_path = Some(path.clone());
        match result {
            Ok(document) => {
                self.preview.update(cx, |preview, cx| {
                    preview.set_document(document, path, root, cx);
                });
                self.last_error = None;
            }
            Err(message) => {
                self.last_error = Some(message.clone());
                self.preview.update(cx, |preview, cx| {
                    preview.set_error(message, path, root, cx);
                });
            }
        }
        cx.notify();
    }

    fn on_search_input_changed(&mut self, input: &Entity<PromptInput>, cx: &mut Context<Self>) {
        let value = input.read(cx).value().to_string();
        if value == self.search_query {
            return;
        }
        self.search_query = value;
        self.schedule_search(cx);
        cx.notify();
    }

    fn schedule_search(&mut self, cx: &mut Context<Self>) {
        self.search_cancel.store(true, Ordering::Relaxed);
        self.search_generation = self.search_generation.wrapping_add(1);
        self.search_results.clear();
        self.search_searching = false;

        let query = self.search_query.trim().to_string();
        let cancel = Arc::new(AtomicBool::new(false));
        self.search_cancel = cancel.clone();
        if query.is_empty() {
            self.last_error = None;
            return;
        }
        let Some(root) = self.workspace_root() else {
            self.last_error = Some(tr(self.language, TextKey::OpenFolderToSearch).to_string());
            return;
        };
        self.search_searching = true;
        self.last_error = None;
        let generation = self.search_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(SEARCH_DEBOUNCE_MS))
                .await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let query_for_task = query.clone();
            let cancel_for_task = cancel.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    if cancel_for_task.load(Ordering::Relaxed) {
                        return Ok(Vec::new());
                    }
                    let workspace = Workspace::new(root);
                    workspace.search_cancellable(&query_for_task, &cancel_for_task)
                })
                .await;
            let request_query = query;
            let request_cancel = cancel;
            this.update(cx, move |this, cx| {
                if !is_current_generation(generation, this.search_generation)
                    || request_cancel.load(Ordering::Relaxed)
                {
                    return;
                }
                if this.search_query.trim() != request_query.as_str() {
                    return;
                }
                this.search_searching = false;
                match result {
                    Ok(hits) => {
                        this.search_results = hits;
                        this.last_error = None;
                    }
                    Err(err) => {
                        this.search_results.clear();
                        let error_text = err.to_string();
                        this.last_error = Some(tr_args(
                            this.language,
                            TextKey::SearchFailed,
                            &[&error_text],
                        ));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_cancel.store(true, Ordering::Relaxed);
        self.search_generation = self.search_generation.wrapping_add(1);
        self.search_query.clear();
        self.search_results.clear();
        self.search_searching = false;
        self.search_cancel = Arc::new(AtomicBool::new(false));
        self.search_input
            .update(cx, |input, cx| input.clear(window, cx));
        cx.notify();
    }

    fn enter_search_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal.is_some() || self.palette_input.is_some() {
            return;
        }
        if self.workspace.is_none() {
            self.last_error = None;
            self.status_message = Some(tr(self.language, TextKey::OpenFolderToSearch).to_string());
            cx.notify();
            return;
        }
        self.sidebar_view = SidebarView::Search;
        self.sidebar_visible = true;
        let input = self.search_input.clone();
        window.focus(&input.focus_handle(cx), cx);
        cx.notify();
    }

    fn open_search_result(
        &mut self,
        path: PathBuf,
        line: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_file(path.clone(), window, cx);
        if let Some(editor) = self.editors.get(&path).cloned() {
            editor.update(cx, |editor, cx| editor.goto_line(line, window, cx));
            window.focus(&editor.focus_handle(cx), cx);
        }
        cx.notify();
    }

    fn discard_palette(&mut self) {
        self.palette_input = None;
        self.palette_subscription = None;
        self.palette_query.clear();
        self.palette_items.clear();
        self.palette_selected = 0;
    }

    fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.modal.is_some() {
            return;
        }
        self.context_menu = None;
        if let Some(input) = self.palette_input.clone() {
            window.focus(&input.focus_handle(cx), cx);
            cx.notify();
            return;
        }
        self.last_error = None;
        self.refresh_palette_files();
        let theme = self.theme;
        let input = cx.new(|cx| PromptInput::new("", theme, cx));
        let subscription = cx.observe_in(&input, window, |this, input, _window, cx| {
            this.on_palette_input_changed(&input, cx);
        });
        self.palette_input = Some(input.clone());
        self.palette_subscription = Some(subscription);
        self.palette_query.clear();
        self.recompute_palette_items();
        self.palette_selected = 0;
        window.focus(&input.focus_handle(cx), cx);
        cx.notify();
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.discard_palette();
        self.restore_focus(window, cx);
        cx.notify();
    }

    fn on_palette_input_changed(&mut self, input: &Entity<PromptInput>, cx: &mut Context<Self>) {
        let value = input.read(cx).value().to_string();
        if value == self.palette_query {
            return;
        }
        self.palette_query = value;
        self.recompute_palette_items();
        self.palette_selected = 0;
        cx.notify();
    }

    fn recompute_palette_items(&mut self) {
        let items =
            palette::filter_palette(self.language, &self.palette_query, &self.palette_files);
        self.palette_items = items.into_iter().take(MAX_PALETTE_ITEMS).collect();
        if self.palette_selected >= self.palette_items.len() {
            self.palette_selected = 0;
        }
    }

    fn execute_palette_item(
        &mut self,
        item: PaletteItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_palette(window, cx);
        match item {
            PaletteItem::File(path) => self.open_file(path, window, cx),
            PaletteItem::Command(action) => match action {
                PaletteAction::OpenFolder => self.open_folder_dialog(window, cx),
                PaletteAction::ToggleTheme => self.toggle_theme(cx),
                PaletteAction::ToggleSidebar => {
                    self.sidebar_visible = !self.sidebar_visible;
                    cx.notify();
                }
                PaletteAction::TogglePreview => {
                    self.preview_visible = !self.preview_visible;
                    self.status_message = Some(
                        tr(
                            self.language,
                            if self.preview_visible {
                                TextKey::PreviewShown
                            } else {
                                TextKey::PreviewHidden
                            },
                        )
                        .to_string(),
                    );
                    cx.notify();
                }
                PaletteAction::ExportActivePdf => {
                    if let Some(path) = self.active_path() {
                        self.start_export_pdf(path, window, cx);
                    } else {
                        self.last_error =
                            Some(tr(self.language, TextKey::NoFileIsOpen).to_string());
                        cx.notify();
                    }
                }
                PaletteAction::ExportActiveDocx => {
                    if let Some(path) = self.active_path() {
                        self.start_export_docx(path, window, cx);
                    } else {
                        self.last_error =
                            Some(tr(self.language, TextKey::NoFileIsOpen).to_string());
                        cx.notify();
                    }
                }
                PaletteAction::ExportActivePptx => {
                    if let Some(path) = self.active_path() {
                        self.start_export_pptx(path, window, cx);
                    } else {
                        self.last_error =
                            Some(tr(self.language, TextKey::NoFileIsOpen).to_string());
                        cx.notify();
                    }
                }
                PaletteAction::ExportActiveXlsx => {
                    if let Some(path) = self.active_path() {
                        self.start_export_xlsx(path, window, cx);
                    } else {
                        self.last_error =
                            Some(tr(self.language, TextKey::NoFileIsOpen).to_string());
                        cx.notify();
                    }
                }
                PaletteAction::ExportActiveCsv => {
                    if let Some(path) = self.active_path() {
                        self.start_export_csv(path, window, cx);
                    } else {
                        self.last_error =
                            Some(tr(self.language, TextKey::NoFileIsOpen).to_string());
                        cx.notify();
                    }
                }
                PaletteAction::ConfigureSync => self.open_sync_remote_modal(window, cx),
                PaletteAction::SyncNow => self.start_sync_now(window, cx),
                PaletteAction::SyncStatus => self.show_sync_status(window, cx),
                PaletteAction::CheckForUpdates => {
                    self.start_update_check(window, cx, true);
                }
                PaletteAction::InstallUpdate => self.request_install_update(window, cx),
                PaletteAction::SetLanguage(language) => {
                    self.set_language(language, cx);
                }
            },
        }
    }

    fn export_text_content(&self, path: &Path, cx: &App) -> std::result::Result<String, String> {
        if let Some(editor) = self.editors.get(path) {
            return Ok(editor.read(cx).content().to_string());
        }
        let workspace = self
            .workspace
            .as_ref()
            .ok_or_else(|| tr(self.language, TextKey::NoFolderIsOpen).to_string())?;
        workspace.read(path).map_err(|err| err.to_string())
    }

    fn resolve_export_document(
        &self,
        path: &Path,
        kind: FileKind,
        format: ExportFormat,
        cx: &App,
    ) -> std::result::Result<Document, String> {
        match kind {
            FileKind::Markdown => {
                let content = self.export_text_content(path, cx)?;
                parse_markdown(&content).map_err(|err| err.to_string())
            }
            FileKind::Plain => {
                let content = self.export_text_content(path, cx)?;
                Ok(plain_text_document(&content))
            }
            FileKind::Html => {
                let workspace = self
                    .workspace
                    .as_ref()
                    .ok_or_else(|| tr(self.language, TextKey::NoFolderIsOpen).to_string())?;
                let content = workspace.read(path).map_err(|err| err.to_string())?;
                parse_html(&content).map_err(|err| err.to_string())
            }
            FileKind::Docx | FileKind::Xlsx | FileKind::Pptx | FileKind::Csv => {
                let workspace = self
                    .workspace
                    .as_ref()
                    .ok_or_else(|| tr(self.language, TextKey::NoFolderIsOpen).to_string())?;
                let bytes = workspace.read_bytes(path).map_err(|err| err.to_string())?;
                match kind {
                    FileKind::Docx => parse_docx(&bytes),
                    FileKind::Xlsx => parse_xlsx_with_region(
                        &bytes,
                        xlsx_region_for_language(self.language.code()),
                    ),
                    FileKind::Pptx => parse_pptx(&bytes),
                    FileKind::Csv => parse_csv(&bytes),
                    _ => {
                        return Err(tr(self.language, format.unsupported_key()).to_string());
                    }
                }
                .map_err(|err| err.to_string())
            }
            FileKind::Pdf => Err(tr(self.language, format.unsupported_key()).to_string()),
        }
    }

    fn start_export_pdf(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.start_export(path, ExportFormat::Pdf, window, cx);
    }

    fn start_export_docx(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.start_export(path, ExportFormat::Docx, window, cx);
    }

    fn start_export_pptx(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.start_export(path, ExportFormat::Pptx, window, cx);
    }

    fn start_export_xlsx(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.start_export(path, ExportFormat::Xlsx, window, cx);
    }

    fn start_export_csv(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.start_export(path, ExportFormat::Csv, window, cx);
    }

    fn start_export(
        &mut self,
        path: PathBuf,
        format: ExportFormat,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = FileKind::from_path(&path);
        if !kind.is_exportable() {
            self.last_error = Some(tr(self.language, format.unsupported_key()).to_string());
            cx.notify();
            return;
        }
        let Some(root) = self.workspace_root() else {
            self.last_error = Some(tr(self.language, TextKey::OpenFolderFirst).to_string());
            cx.notify();
            return;
        };
        let office_conversion = pdf_export_uses_office_conversion(kind, format).then(|| {
            (
                root.join(&path),
                std::env::temp_dir().join("notes-office-preview"),
            )
        });
        let structural_document = match self.resolve_export_document(&path, kind, format, cx) {
            Ok(document) => Ok(document),
            Err(err) if office_conversion.is_some() => Err(err),
            Err(err) => {
                self.last_error = Some(tr_args(self.language, format.error_key(), &[&err]));
                cx.notify();
                return;
            }
        };
        let title = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned());
        let suggested = format.suggested_name(&path);
        let directory = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .map_or_else(|| root.clone(), |parent| root.join(parent));
        let base_dir = self.workspace.as_ref().and_then(|workspace| {
            let root = workspace.root();
            let full = root.join(&path);
            if full.is_file() {
                Some(
                    full.parent()
                        .map_or_else(|| root.to_path_buf(), Path::to_path_buf),
                )
            } else {
                None
            }
        });
        let options = ExportOptions {
            base_dir,
            page_numbers: true,
        };
        let receiver = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn_in(window, async move |this, cx| {
            let selected = match receiver.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) | Err(_) => {
                    this.update_in(cx, |this, window, cx| {
                        this.restore_focus(window, cx);
                        cx.notify();
                    })
                    .ok();
                    return;
                }
                Ok(Err(err)) => {
                    let error_text = err.to_string();
                    this.update_in(cx, |this, _window, cx| {
                        this.last_error =
                            Some(tr_args(this.language, format.error_key(), &[&error_text]));
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            let dest = format.ensure_extension(selected);
            let dest_for_task = dest.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    let structural = structural_document.as_ref().map_err(|err| err.clone());
                    let bytes = match format {
                        ExportFormat::Pdf => {
                            let converted =
                                office_conversion
                                    .as_ref()
                                    .and_then(|(source_abs, cache_root)| {
                                        converted_office_pdf_bytes(source_abs, cache_root)
                                    });
                            if let Some(bytes) = converted {
                                bytes
                            } else {
                                let document = structural?;
                                document_to_pdf_with_options(document, title.as_deref(), &options)
                                    .map_err(|err| err.to_string())?
                            }
                        }
                        ExportFormat::Docx => {
                            let document = structural?;
                            document_to_docx(
                                document,
                                title.as_deref(),
                                options.base_dir.as_deref(),
                            )
                            .map_err(|err| err.to_string())?
                        }
                        ExportFormat::Pptx => {
                            let document = structural?;
                            document_to_pptx(
                                document,
                                title.as_deref(),
                                options.base_dir.as_deref(),
                            )
                            .map_err(|err| err.to_string())?
                        }
                        ExportFormat::Xlsx => {
                            let document = structural?;
                            document_to_xlsx(document, title.as_deref())
                                .map_err(|err| err.to_string())?
                        }
                        ExportFormat::Csv => {
                            let document = structural?;
                            document_to_csv(document).map_err(|err| err.to_string())?
                        }
                    };
                    write_export_atomic(&dest_for_task, &bytes).map_err(|err| err.to_string())?;
                    Ok::<PathBuf, String>(dest_for_task)
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(path) => {
                        let path_text = path.display().to_string();
                        this.status_message =
                            Some(tr_args(this.language, TextKey::ExportedTo, &[&path_text]));
                        this.last_error = None;
                    }
                    Err(err) => {
                        this.last_error = Some(tr_args(this.language, format.error_key(), &[&err]));
                    }
                }
                this.restore_focus(window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn active_path(&self) -> Option<PathBuf> {
        self.active_tab
            .and_then(|index| self.tabs.get(index))
            .map(|tab| tab.path.clone())
    }

    fn activate_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        self.active_tab = Some(index);
        self.context_menu = None;
        self.sync_tree_selection(cx);
        self.reset_office_visual_for_navigation(cx);
        self.update_preview_for_active_tab(cx);
        self.restore_focus(window, cx);
        cx.notify();
    }

    fn close_tab_at(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        let was_active = self.active_tab == Some(index);
        let path = self.tabs[index].path.clone();
        tabs::close_tab(&mut self.tabs, &mut self.active_tab, index);
        self.cleanup_tab_state(&path);
        self.sync_tree_selection(cx);
        if was_active {
            self.reset_office_visual_for_navigation(cx);
            self.update_preview_for_active_tab(cx);
        }
        self.restore_focus(window, cx);
        cx.notify();
    }

    fn request_close_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        if tab.dirty {
            let path = tab.path.clone();
            self.open_confirm_modal(Modal::UnsavedCloseTab { path }, window, cx);
        } else {
            self.close_tab_at(index, window, cx);
        }
    }

    fn cleanup_tab_state(&mut self, path: &Path) {
        self.editors.remove(path);
        self.editor_subscriptions.remove(path);
        self.saved_contents.remove(path);
        self.markdown_requested.remove(path);
        self.markdown_documents.remove(path);
        self.html_cache.remove(path);
        if self
            .office_visual
            .as_ref()
            .is_some_and(|visual| visual.source == path)
        {
            self.office_visual = None;
        }
        if self.office_visual_pending.as_deref() == Some(path) {
            self.office_visual_pending = None;
        }
        if self.office_visual_unavailable.as_deref() == Some(path) {
            self.office_visual_unavailable = None;
        }
    }

    fn force_close_tab_paths(
        &mut self,
        paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target_paths: Vec<PathBuf> = self
            .tabs
            .iter()
            .filter(|tab| paths.contains(&tab.path))
            .map(|tab| tab.path.clone())
            .collect();
        if target_paths.is_empty() {
            return;
        }
        let active_path = self
            .active_tab
            .and_then(|index| self.tabs.get(index))
            .map(|tab| tab.path.clone());
        let closes_active = active_path
            .as_ref()
            .is_some_and(|path| target_paths.contains(path));
        let indices: Vec<usize> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| target_paths.contains(&tab.path))
            .map(|(index, _)| index)
            .collect();
        for index in indices.into_iter().rev() {
            let path = self.tabs[index].path.clone();
            tabs::close_tab(&mut self.tabs, &mut self.active_tab, index);
            self.cleanup_tab_state(&path);
        }
        self.sync_tree_selection(cx);
        if closes_active {
            self.reset_office_visual_for_navigation(cx);
            self.update_preview_for_active_tab(cx);
        }
        self.restore_focus(window, cx);
        cx.notify();
    }

    fn close_tab_paths_with_prompt(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets: Vec<PathBuf> = self
            .tabs
            .iter()
            .filter(|tab| paths.contains(&tab.path))
            .map(|tab| tab.path.clone())
            .collect();
        if targets.is_empty() {
            return;
        }
        let any_dirty = self
            .tabs
            .iter()
            .any(|tab| targets.contains(&tab.path) && tab.dirty);
        if any_dirty {
            self.open_confirm_modal(Modal::UnsavedBulkClose { paths: targets }, window, cx);
        } else {
            let count = targets.len();
            self.force_close_tab_paths(&targets, window, cx);
            self.last_error = None;
            let count_text = count.to_string();
            self.status_message = Some(if count == 1 {
                tr(self.language, TextKey::ClosedOne).to_string()
            } else {
                tr_args(self.language, TextKey::ClosedMany, &[&count_text])
            });
            cx.notify();
        }
    }

    fn open_tab_context_menu(
        &mut self,
        path: PathBuf,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.modal.is_some() || self.palette_input.is_some() {
            return;
        }
        if !self.tabs.iter().any(|tab| tab.path == path) {
            return;
        }
        let target = ContextTarget::Tab { path };
        let items = context_menu::items_for_target(self.language, &target);
        self.context_menu = Some(ContextMenuState {
            position,
            items,
            target,
        });
        cx.notify();
    }

    fn open_editor_context_menu(
        &mut self,
        position: Point<Pixels>,
        editor: &Entity<Editor>,
        cx: &mut Context<Self>,
    ) {
        if self.modal.is_some() || self.palette_input.is_some() {
            return;
        }
        let Some(path) = self
            .editors
            .iter()
            .find_map(|(path, candidate)| (candidate == editor).then(|| path.clone()))
        else {
            return;
        };
        let Some(tab) = self.tabs.iter().find(|tab| tab.path == path) else {
            return;
        };
        let items = context_menu::editor_menu_items(
            self.language,
            tab.kind == FileKind::Markdown,
            editor.read(cx).is_read_only(),
        );
        self.context_menu = Some(ContextMenuState {
            position,
            items,
            target: ContextTarget::Editor,
        });
        cx.notify();
    }

    fn sync_tree_selection(&self, cx: &mut Context<Self>) {
        let selected = self
            .active_tab
            .and_then(|index| self.tabs.get(index))
            .map(|tab| tab.path.clone());
        self.tree
            .update(cx, |tree, cx| tree.set_selected(selected, cx));
    }

    fn restore_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.active_tab
            && let Some(tab) = self.tabs.get(index)
            && let Some(editor) = self.editors.get(&tab.path)
        {
            window.focus(&editor.focus_handle(cx), cx);
            return;
        }
        window.focus(&self.focus_handle, cx);
    }

    fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        self.theme_kind = self.theme_kind.toggled();
        self.theme = Theme::for_kind(self.theme_kind);
        self.config.theme = self.theme_kind;
        let theme = self.theme;
        self.tree.update(cx, |tree, cx| tree.set_theme(theme, cx));
        self.preview
            .update(cx, |preview, cx| preview.set_theme(theme, cx));
        self.pdf_view
            .update(cx, |pdf_view, cx| pdf_view.set_theme(theme, cx));
        for editor in self.editors.values() {
            editor.update(cx, |editor, cx| editor.set_theme(theme, cx));
        }
        if let Some(input) = &self.prompt_input {
            input.update(cx, |input, cx| input.set_theme(theme, cx));
        }
        self.search_input
            .update(cx, |input, cx| input.set_theme(theme, cx));
        if let Some(input) = &self.palette_input {
            input.update(cx, |input, cx| input.set_theme(theme, cx));
        }

        if let Err(err) = self.config.save() {
            self.last_error = Some(tr_args(
                self.language,
                TextKey::CouldNotSaveConfig,
                &[&err.to_string()],
            ));
        } else {
            self.last_error = None;
            self.status_message = Some(tr_args(
                self.language,
                TextKey::StatusTheme,
                &[self.theme_kind.display_name(self.language)],
            ));
        }
        cx.notify();
    }

    fn set_language(&mut self, language: Language, cx: &mut Context<Self>) {
        self.language = language;
        self.config.language = language;
        self.context_menu = None;
        self.discard_palette();
        self.tree
            .update(cx, |tree, cx| tree.set_language(language, cx));
        self.preview
            .update(cx, |preview, cx| preview.set_language(language, cx));
        self.pdf_view
            .update(cx, |pdf_view, cx| pdf_view.set_language(language, cx));
        self.last_error = None;
        self.pdf_error = None;
        self.status_message = Some(tr_args(
            language,
            TextKey::StatusLanguage,
            &[language.display_name()],
        ));
        self.html_cache.clear();
        let active_office = self
            .active_tab
            .and_then(|index| self.tabs.get(index))
            .is_some_and(|tab| {
                matches!(
                    tab.kind,
                    FileKind::Docx | FileKind::Xlsx | FileKind::Pptx | FileKind::Csv
                )
            });
        if active_office {
            self.update_preview_for_active_tab(cx);
        }
        if let Err(err) = self.config.save() {
            self.last_error = Some(tr_args(
                language,
                TextKey::CouldNotSaveConfig,
                &[&err.to_string()],
            ));
        }
        cx.notify();
    }

    fn on_language_click(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let next = self.language.next();
        self.set_language(next, cx);
    }

    fn open_folder_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });

        cx.spawn_in(window, async move |this, cx| {
            let selected = match receiver.await {
                Ok(Ok(paths)) => paths.and_then(|paths| paths.into_iter().next()),
                Ok(Err(err)) => {
                    this.update(cx, |this, cx| {
                        this.last_error = Some(tr_args(
                            this.language,
                            TextKey::CouldNotOpenFolderPicker,
                            &[&err.to_string()],
                        ));
                        cx.notify();
                    })
                    .ok();
                    return;
                }
                Err(_) => {
                    this.update(cx, |this, cx| {
                        this.last_error =
                            Some(tr(this.language, TextKey::FolderPickerClosed).to_string());
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };

            this.update_in(cx, |this, window, cx| {
                if let Some(path) = selected {
                    this.open_workspace(path, window, cx);
                } else {
                    this.restore_focus(window, cx);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    // --- Tree operations and prompts -------------------------------------

    fn start_workspace_watcher(
        &mut self,
        root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.watcher = None;
        self.watcher_generation = self.watcher_generation.wrapping_add(1);
        let generation = self.watcher_generation;
        match WorkspaceWatcher::start(root) {
            Ok((watcher, receiver)) => {
                self.watcher = Some(watcher);
                cx.spawn_in(window, async move |this, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(WATCH_POLL_MS))
                            .await;
                        let mut events = Vec::new();
                        let mut disconnected = false;
                        loop {
                            match receiver.try_recv() {
                                Ok(event) => events.push(event),
                                Err(TryRecvError::Empty) => break,
                                Err(TryRecvError::Disconnected) => {
                                    disconnected = true;
                                    break;
                                }
                            }
                        }
                        let keep_going = this
                            .update_in(cx, move |this, window, cx| {
                                if this.watcher_generation != generation {
                                    return false;
                                }
                                if !events.is_empty() {
                                    this.handle_watcher_events(events, window, cx);
                                }
                                !disconnected
                            })
                            .unwrap_or(false);
                        if !keep_going {
                            break;
                        }
                    }
                })
                .detach();
            }
            Err(error) => {
                self.status_message = Some(tr_args(
                    self.language,
                    TextKey::FileWatcherUnavailable,
                    &[&error],
                ));
            }
        }
    }

    fn handle_watcher_events(
        &mut self,
        events: Vec<PathEvent>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let events = watcher::coalesce_events(events);
        if events.is_empty() || self.workspace.is_none() {
            return;
        }
        let Some(root) = self.workspace_root() else {
            return;
        };
        self.refresh_tree(cx);

        let tabs_snapshot = self.tabs.clone();
        let active_path = self.active_path();
        let mut status_message: Option<String> = None;
        let mut error_message: Option<String> = None;
        let mut reloaded = false;

        for tab in &tabs_snapshot {
            let Some(event) = events
                .iter()
                .find(|event| watcher::event_affects_target(event, &tab.path))
            else {
                continue;
            };
            match tab.kind {
                FileKind::Markdown | FileKind::Plain => {
                    let disk = match self.workspace.as_ref() {
                        Some(workspace) => match workspace.read(&tab.path) {
                            Ok(content) => DiskRead::Content(content),
                            Err(CoreError::NotFound(_)) => DiskRead::NotFound,
                            Err(err) => DiskRead::Error(err.to_string()),
                        },
                        None => continue,
                    };
                    let Some(editor) = self.editors.get(&tab.path).cloned() else {
                        continue;
                    };
                    let user_content = editor.read(cx).content().to_string();
                    let saved_content = self
                        .saved_contents
                        .get(&tab.path)
                        .cloned()
                        .unwrap_or_default();
                    let dirty = self
                        .tabs
                        .iter()
                        .find(|candidate| candidate.path == tab.path)
                        .map_or(tab.dirty, |candidate| candidate.dirty);
                    match watcher::decide_editable_change(
                        &disk,
                        &user_content,
                        &saved_content,
                        dirty,
                    ) {
                        EditAction::None => {}
                        EditAction::Reload { content } => {
                            self.saved_contents
                                .insert(tab.path.clone(), content.clone());
                            if let Some(candidate) =
                                self.tabs.iter_mut().find(|t| t.path == tab.path)
                            {
                                candidate.dirty = false;
                            }
                            editor.update(cx, |editor, cx| {
                                editor.set_content(content, window, cx);
                            });
                            self.markdown_requested.remove(&tab.path);
                            self.markdown_documents.remove(&tab.path);
                            if tab.kind == FileKind::Markdown
                                && active_path.as_deref() == Some(tab.path.as_path())
                            {
                                self.update_preview_for_active_tab(cx);
                            }
                            status_message = Some(
                                tr(self.language, TextKey::StatusReloadedFromDisk).to_string(),
                            );
                            reloaded = true;
                        }
                        EditAction::MarkClean => {
                            if let DiskRead::Content(content) = &disk {
                                self.saved_contents
                                    .insert(tab.path.clone(), content.clone());
                            }
                            if let Some(candidate) =
                                self.tabs.iter_mut().find(|t| t.path == tab.path)
                            {
                                candidate.dirty = false;
                            }
                        }
                        EditAction::WarnConflict => {
                            error_message =
                                Some(tr(self.language, TextKey::FileChangedConflict).to_string());
                        }
                        EditAction::WarnDeleted => {
                            error_message =
                                Some(tr(self.language, TextKey::FileRemovedOnDisk).to_string());
                            self.markdown_requested.remove(&tab.path);
                            self.markdown_documents.remove(&tab.path);
                        }
                        EditAction::WarnError => {
                            let detail = match &disk {
                                DiskRead::Error(message) => message.clone(),
                                _ => String::new(),
                            };
                            error_message = Some(tr_args(
                                self.language,
                                TextKey::FileReloadFailed,
                                &[&detail],
                            ));
                        }
                    }
                }
                FileKind::Html
                | FileKind::Docx
                | FileKind::Xlsx
                | FileKind::Pptx
                | FileKind::Csv => {
                    self.html_cache.remove(&tab.path);
                    self.markdown_requested.remove(&tab.path);
                    self.markdown_documents.remove(&tab.path);
                    if active_path.as_deref() == Some(tab.path.as_path()) {
                        if supports_office_visual_preview(tab.kind) {
                            self.reset_office_visual();
                            self.office_visual_unavailable = None;
                            self.clear_pdf_view(cx);
                        }
                        self.update_preview_for_active_tab(cx);
                    }
                }
                FileKind::Pdf => {
                    if active_path.as_deref() == Some(tab.path.as_path()) {
                        let abs_path = root.join(&tab.path);
                        if event.kind == FsEventKind::Removed || !abs_path.is_file() {
                            self.pdf_view.update(cx, |view, cx| view.clear(cx));
                            error_message =
                                Some(tr(self.language, TextKey::FileRemovedOnDisk).to_string());
                        } else {
                            let pdf_path = tab.path.clone();
                            let root = root.clone();
                            self.pdf_view.update(cx, |view, cx| {
                                view.reload(pdf_path, root, cx);
                            });
                        }
                    }
                }
            }
        }

        if let Some(message) = error_message {
            self.last_error = Some(message);
        } else if reloaded {
            self.last_error = None;
        }
        if let Some(message) = status_message {
            self.status_message = Some(message);
        }
        cx.notify();
    }

    fn refresh_tree(&mut self, cx: &mut Context<Self>) {
        if let Some(workspace) = self.workspace.as_ref() {
            self.tree.update(cx, |tree, cx| tree.refresh(workspace, cx));
        }
        self.refresh_palette_files();
    }

    fn refresh_palette_files(&mut self) {
        let result = self.workspace.as_ref().map(Workspace::list_files);
        match result {
            Some(Ok(files)) => self.palette_files = files,
            Some(Err(err)) => {
                self.palette_files.clear();
                self.last_error = Some(tr_args(
                    self.language,
                    TextKey::CouldNotListFiles,
                    &[&err.to_string()],
                ));
            }
            None => self.palette_files.clear(),
        }
        if self.palette_input.is_some() {
            self.recompute_palette_items();
        }
    }

    fn target_dir_for_new(&self, cx: &App) -> PathBuf {
        match self.tree.read(cx).selected_node() {
            Some(node) if node.is_dir => node.path.clone(),
            Some(node) => node
                .path
                .parent()
                .map_or_else(PathBuf::new, Path::to_path_buf),
            None => PathBuf::new(),
        }
    }

    fn start_new_file_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.is_none() {
            self.status_message = Some(tr(self.language, TextKey::OpenFolderFirst).to_string());
            self.last_error = None;
            cx.notify();
            return;
        }
        let dir = self.target_dir_for_new(cx);
        self.open_text_modal(Modal::NewFile { dir }, "", window, cx);
    }

    fn start_rename_for(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if path.as_os_str().is_empty() {
            self.last_error = Some(tr(self.language, TextKey::CannotRenameRoot).to_string());
            cx.notify();
            return;
        }
        let name = path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        self.open_text_modal(Modal::Rename { path }, &name, window, cx);
    }

    fn dismiss_context_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
            self.restore_focus(window, cx);
            cx.notify();
        }
    }

    fn execute_context_action(
        &mut self,
        action: ContextAction,
        target: ContextTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            ContextTarget::Tree {
                selection,
                primary,
                is_dir,
            } => {
                self.execute_tree_context_action(action, selection, primary, is_dir, window, cx);
            }
            ContextTarget::Tab { path } => {
                self.execute_tab_context_action(action, path, window, cx);
            }
            ContextTarget::Editor => {
                self.execute_editor_context_action(action, window, cx);
            }
        }
    }

    fn execute_tree_context_action(
        &mut self,
        action: ContextAction,
        selection: Vec<PathBuf>,
        primary: PathBuf,
        is_dir: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            ContextAction::ExportPdf => {
                self.start_export_pdf(primary, window, cx);
            }
            ContextAction::ExportDocx => {
                self.start_export_docx(primary, window, cx);
            }
            ContextAction::ExportPptx => {
                self.start_export_pptx(primary, window, cx);
            }
            ContextAction::ExportXlsx => {
                self.start_export_xlsx(primary, window, cx);
            }
            ContextAction::ExportCsv => {
                self.start_export_csv(primary, window, cx);
            }
            ContextAction::Open => {
                if is_dir {
                    if let Some(workspace) = self.workspace.as_ref() {
                        self.tree
                            .update(cx, |tree, cx| tree.toggle_dir(&primary, workspace, cx));
                    }
                } else {
                    self.open_file(primary, window, cx);
                }
            }
            ContextAction::NewFile => {
                if self.workspace.is_none() {
                    self.status_message =
                        Some(tr(self.language, TextKey::OpenFolderFirst).to_string());
                    self.last_error = None;
                    cx.notify();
                    return;
                }
                let dir = context_new_target_dir(&selection, &primary, is_dir);
                self.open_text_modal(Modal::NewFile { dir }, "", window, cx);
            }
            ContextAction::NewFolder => {
                if self.workspace.is_none() {
                    self.status_message =
                        Some(tr(self.language, TextKey::OpenFolderFirst).to_string());
                    self.last_error = None;
                    cx.notify();
                    return;
                }
                let dir = context_new_target_dir(&selection, &primary, is_dir);
                self.open_text_modal(Modal::NewFolder { dir }, "", window, cx);
            }
            ContextAction::Rename => {
                if selection.len() <= 1 {
                    self.start_rename_for(primary, window, cx);
                }
            }
            ContextAction::Delete => {
                if selection.is_empty() {
                    return;
                }
                self.open_confirm_modal(Modal::DeleteConfirm { paths: selection }, window, cx);
            }
            ContextAction::Duplicate => {
                self.duplicate_selection(selection, primary, cx);
            }
            ContextAction::CopyPath => {
                let path = primary.display().to_string();
                let status = tr_args(self.language, TextKey::CopiedPath, &[&path]);
                self.copy_text_to_clipboard(path, status, cx);
            }
            ContextAction::CopyName => {
                let name = primary.file_name().map_or_else(
                    || primary.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                );
                let status = tr_args(self.language, TextKey::CopiedName, &[&name]);
                self.copy_text_to_clipboard(name, status, cx);
            }
            ContextAction::CopyPaths => {
                let text = selection
                    .iter()
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join("\n");
                let count = selection.len().to_string();
                let status = tr_args(self.language, TextKey::CopiedPaths, &[&count]);
                self.copy_text_to_clipboard(text, status, cx);
            }
            ContextAction::Refresh => {
                self.refresh_tree(cx);
                self.last_error = None;
                self.status_message = Some(tr(self.language, TextKey::Refreshed).to_string());
                cx.notify();
            }
            ContextAction::Reveal => {
                self.reveal_path(&primary, cx);
            }
            ContextAction::Close
            | ContextAction::CloseOthers
            | ContextAction::CloseAll
            | ContextAction::Cut
            | ContextAction::Copy
            | ContextAction::Paste
            | ContextAction::SelectAll
            | ContextAction::Format(_) => {}
        }
    }

    fn execute_tab_context_action(
        &mut self,
        action: ContextAction,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            ContextAction::Close => {
                if let Some(index) = self.tabs.iter().position(|tab| tab.path == path) {
                    self.request_close_tab(index, window, cx);
                }
            }
            ContextAction::CloseOthers => {
                if !self.tabs.iter().any(|tab| tab.path == path) {
                    return;
                }
                let tab_paths: Vec<PathBuf> =
                    self.tabs.iter().map(|tab| tab.path.clone()).collect();
                let targets = context_menu::close_others_paths(&tab_paths, &path);
                self.close_tab_paths_with_prompt(targets, window, cx);
            }
            ContextAction::CloseAll => {
                let tab_paths: Vec<PathBuf> =
                    self.tabs.iter().map(|tab| tab.path.clone()).collect();
                let targets = context_menu::close_all_paths(&tab_paths);
                self.close_tab_paths_with_prompt(targets, window, cx);
            }
            ContextAction::ExportPdf => {
                self.start_export_pdf(path, window, cx);
            }
            ContextAction::ExportDocx => {
                self.start_export_docx(path, window, cx);
            }
            ContextAction::ExportPptx => {
                self.start_export_pptx(path, window, cx);
            }
            ContextAction::ExportXlsx => {
                self.start_export_xlsx(path, window, cx);
            }
            ContextAction::ExportCsv => {
                self.start_export_csv(path, window, cx);
            }
            ContextAction::CopyPath => {
                let path_text = path.display().to_string();
                let status = tr_args(self.language, TextKey::CopiedPath, &[&path_text]);
                self.copy_text_to_clipboard(path_text, status, cx);
            }
            ContextAction::CopyName => {
                let name = path.file_name().map_or_else(
                    || path.display().to_string(),
                    |name| name.to_string_lossy().into_owned(),
                );
                let status = tr_args(self.language, TextKey::CopiedName, &[&name]);
                self.copy_text_to_clipboard(name, status, cx);
            }
            _ => {}
        }
    }

    fn execute_editor_context_action(
        &mut self,
        action: ContextAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self
            .active_tab
            .and_then(|index| self.tabs.get(index))
            .cloned()
        else {
            return;
        };
        let Some(editor) = self.editors.get(&tab.path).cloned() else {
            return;
        };
        window.focus(&editor.focus_handle(cx), cx);
        match action {
            ContextAction::Cut => {
                editor.update(cx, |editor, cx| editor.cut_selection(window, cx));
            }
            ContextAction::Copy => {
                editor.update(cx, |editor, cx| editor.copy_selection(cx));
            }
            ContextAction::Paste => {
                editor.update(cx, |editor, cx| editor.paste_clipboard(window, cx));
            }
            ContextAction::SelectAll => {
                editor.update(cx, |editor, cx| editor.select_all_text(window, cx));
            }
            ContextAction::Format(format_action) => {
                editor.update(cx, |editor, cx| {
                    editor.apply_format(format_action, window, cx);
                });
            }
            _ => {}
        }
        cx.notify();
    }

    fn duplicate_selection(
        &mut self,
        paths: Vec<PathBuf>,
        primary: PathBuf,
        cx: &mut Context<Self>,
    ) {
        if self.workspace.is_none() {
            self.status_message = Some(tr(self.language, TextKey::OpenFolderFirst).to_string());
            self.last_error = None;
            cx.notify();
            return;
        }
        let mut created = Vec::new();
        let mut primary_copy = None;
        let mut first_error = None;
        if let Some(workspace) = self.workspace.as_ref() {
            for path in &paths {
                match workspace.duplicate(path) {
                    Ok(new_path) => {
                        if path == &primary {
                            primary_copy = Some(new_path.clone());
                        }
                        created.push(new_path);
                    }
                    Err(err) => {
                        if first_error.is_none() {
                            let path_text = path.display().to_string();
                            let error_text = err.to_string();
                            first_error = Some(tr_args(
                                self.language,
                                TextKey::CouldNotDuplicate,
                                &[&path_text, &error_text],
                            ));
                        }
                    }
                }
            }
        }
        if !created.is_empty() {
            self.refresh_tree(cx);
            let selected = primary_copy.or_else(|| created.last().cloned());
            self.tree
                .update(cx, |tree, cx| tree.set_selected(selected, cx));
            self.status_message = Some(match created.as_slice() {
                [only] => {
                    let path_text = only.display().to_string();
                    tr_args(self.language, TextKey::DuplicatedAs, &[&path_text])
                }
                _ => {
                    let count = created.len().to_string();
                    tr_args(self.language, TextKey::DuplicatedNItems, &[&count])
                }
            });
        }
        if let Some(err) = first_error {
            self.last_error = Some(err);
        } else if !created.is_empty() {
            self.last_error = None;
        }
        cx.notify();
    }

    fn copy_text_to_clipboard(&mut self, text: String, status: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.status_message = Some(status);
        self.last_error = None;
        cx.notify();
    }

    fn reveal_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(root) = self.workspace_root() else {
            self.last_error = Some(tr(self.language, TextKey::OpenFolderFirst).to_string());
            cx.notify();
            return;
        };
        let absolute = root.join(path);
        let directory = if absolute.is_dir() {
            absolute
        } else {
            absolute
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_else(|| root.clone())
        };
        let command =
            context_menu::reveal_command(&directory, context_menu::current_reveal_platform());
        let Some((program, args)) = command.split_first() else {
            self.last_error = Some(tr(self.language, TextKey::CouldNotBuildReveal).to_string());
            cx.notify();
            return;
        };
        let directory_text = directory.display().to_string();
        match Command::new(program).args(args).spawn() {
            Ok(_) => {
                self.last_error = None;
                self.status_message = Some(tr_args(
                    self.language,
                    TextKey::Revealed,
                    &[&directory_text],
                ));
            }
            Err(err) => {
                let error_text = err.to_string();
                self.last_error = Some(tr_args(
                    self.language,
                    TextKey::CouldNotReveal,
                    &[&directory_text, &error_text],
                ));
            }
        }
        cx.notify();
    }

    fn open_text_modal(
        &mut self,
        modal: Modal,
        initial: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.discard_palette();
        self.context_menu = None;
        let theme = self.theme;
        let input = cx.new(|cx| PromptInput::new(initial, theme, cx));
        self.modal = Some(modal);
        self.prompt_input = Some(input.clone());
        self.last_error = None;
        window.focus(&input.focus_handle(cx), cx);
        cx.notify();
    }

    fn open_confirm_modal(&mut self, modal: Modal, window: &mut Window, cx: &mut Context<Self>) {
        self.discard_palette();
        self.context_menu = None;
        self.modal = Some(modal);
        self.prompt_input = None;
        self.last_error = None;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn close_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.modal = None;
        self.prompt_input = None;
        self.last_error = None;
        self.restore_focus(window, cx);
        cx.notify();
    }

    fn prompt_value(&self, cx: &App) -> Option<String> {
        self.prompt_input
            .as_ref()
            .map(|input| input.read(cx).value().to_string())
    }

    fn submit_text_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(modal) = self.modal.clone() else {
            return;
        };
        let name = self.prompt_value(cx).unwrap_or_default().trim().to_string();
        if matches!(modal, Modal::SyncRemote) {
            if name.is_empty() {
                self.last_error = Some(tr(self.language, TextKey::SyncRemoteEmpty).to_string());
                cx.notify();
                return;
            }
            if notes_core::has_embedded_credentials(&name) {
                self.last_error =
                    Some(tr(self.language, TextKey::SyncRemoteHasCredentials).to_string());
                cx.notify();
                return;
            }
            self.submit_sync_remote(name, window, cx);
            return;
        }
        if name.is_empty() {
            self.last_error = Some(tr(self.language, TextKey::NameCannotBeEmpty).to_string());
            cx.notify();
            return;
        }
        match modal {
            Modal::NewFile { dir } => self.create_new_file(dir, name, window, cx),
            Modal::NewFolder { dir } => self.create_new_folder(dir, name, window, cx),
            Modal::Rename { path } => self.rename_path(path, name, window, cx),
            Modal::PdfNote { path, page, x, y } => {
                self.add_pdf_note(path, page, (x, y), name, window, cx)
            }
            Modal::PdfText { path, page, x, y } => {
                self.add_pdf_text(path, page, (x, y), name, window, cx)
            }
            Modal::DeleteConfirm { .. }
            | Modal::UnsavedCloseTab { .. }
            | Modal::UnsavedBulkClose { .. }
            | Modal::UnsavedQuit
            | Modal::DeletePdfPage { .. } => {}
            Modal::SyncRemote => {}
        }
    }

    fn open_sync_remote_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace_root().is_none() {
            self.last_error = Some(tr(self.language, TextKey::OpenFolderFirst).to_string());
            cx.notify();
            return;
        }
        let initial = self.config.sync_remote.clone().unwrap_or_default();
        self.open_text_modal(Modal::SyncRemote, &initial, window, cx);
    }

    fn submit_sync_remote(&mut self, remote: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.workspace_root() else {
            self.last_error = Some(tr(self.language, TextKey::OpenFolderFirst).to_string());
            cx.notify();
            return;
        };
        self.modal = None;
        self.prompt_input = None;
        self.last_error = None;
        self.restore_focus(window, cx);

        self.config.sync_remote = Some(remote.clone());
        if let Err(err) = self.config.save() {
            self.last_error = Some(tr_args(
                self.language,
                TextKey::CouldNotSaveConfig,
                &[&err.to_string()],
            ));
            cx.notify();
            return;
        }
        let branch = self.config.sync_branch.clone();
        self.status_message = Some(tr(self.language, TextKey::SyncConfiguring).to_string());
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    GitSync::new(root)
                        .configure_remote(&remote, branch.as_deref())
                        .map_err(|err| err.to_string())
                })
                .await;
            this.update_in(cx, |this, _window, cx| {
                match result {
                    Ok(()) => {
                        this.last_error = None;
                        this.status_message =
                            Some(tr(this.language, TextKey::SyncRemoteConfigured).to_string());
                    }
                    Err(err) => {
                        this.last_error = Some(tr_args(
                            this.language,
                            TextKey::SyncConfigureFailed,
                            &[&err],
                        ));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn start_sync_now(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.workspace_root() else {
            self.last_error = Some(tr(self.language, TextKey::OpenFolderFirst).to_string());
            cx.notify();
            return;
        };
        let Some(remote) = self
            .config
            .sync_remote
            .clone()
            .filter(|value| !value.trim().is_empty())
        else {
            self.last_error = Some(tr(self.language, TextKey::SyncNotConfigured).to_string());
            cx.notify();
            return;
        };
        let branch = self.config.sync_branch.clone();
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or(0);
        let message = format!("Notes sync: {seconds}");
        self.last_error = None;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    GitSync::new(root)
                        .sync_now(&remote, branch.as_deref(), &message)
                        .map_err(|err| err.to_string())
                })
                .await;
            this.update_in(cx, |this, _window, cx| {
                match result {
                    Ok(outcome) => {
                        this.last_error = None;
                        let changed = outcome.committed || outcome.pulled || outcome.pushed;
                        this.status_message = Some(
                            tr(
                                this.language,
                                if changed {
                                    TextKey::SyncComplete
                                } else {
                                    TextKey::SyncNothingToSync
                                },
                            )
                            .to_string(),
                        );
                        this.refresh_tree(cx);
                    }
                    Err(err) => {
                        this.last_error =
                            Some(tr_args(this.language, TextKey::SyncFailed, &[&err]));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn show_sync_status(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.workspace_root() else {
            self.last_error = Some(tr(self.language, TextKey::OpenFolderFirst).to_string());
            cx.notify();
            return;
        };
        self.last_error = None;
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { GitSync::new(root).status().map_err(|err| err.to_string()) })
                .await;
            this.update_in(cx, |this, _window, cx| {
                match result {
                    Ok(status) => {
                        this.last_error = None;
                        this.status_message = Some(sync_status_message(this.language, &status));
                    }
                    Err(err) => {
                        this.last_error =
                            Some(tr_args(this.language, TextKey::SyncStatusFailed, &[&err]));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn start_update_check(&mut self, window: &mut Window, cx: &mut Context<Self>, manual: bool) {
        if self.update_checking || self.update_installing {
            return;
        }
        self.update_checking = true;
        if manual {
            self.last_error = None;
            self.status_message =
                Some(tr(self.language, TextKey::StatusCheckingForUpdates).to_string());
            cx.notify();
        }
        let current_version = env!("CARGO_PKG_VERSION").to_string();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    notes_core::check_for_update(&current_version).map_err(|err| err.to_string())
                })
                .await;
            this.update_in(cx, |this, _window, cx| {
                this.update_checking = false;
                match result {
                    Ok(Some(update)) => {
                        let message = tr_args(
                            this.language,
                            TextKey::StatusUpdateAvailable,
                            &[&update.version],
                        );
                        this.update_available = Some(update);
                        if manual {
                            this.last_error = None;
                            this.status_message = Some(message);
                        } else if this.last_error.is_none() && this.status_message.is_none() {
                            this.status_message = Some(message);
                        }
                    }
                    Ok(None) => {
                        this.update_available = None;
                        if manual {
                            this.last_error = None;
                            this.status_message =
                                Some(tr(this.language, TextKey::StatusUpdateUpToDate).to_string());
                        }
                    }
                    Err(err) => {
                        if manual {
                            this.status_message = None;
                            this.last_error = Some(tr_args(
                                this.language,
                                TextKey::StatusUpdateCheckFailed,
                                &[&bounded_update_error(&err)],
                            ));
                        }
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn request_install_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.update_installing || self.update_checking {
            return;
        }
        if let Some(update) = self.update_available.clone() {
            self.begin_install_update(update, window, cx);
            return;
        }
        self.update_checking = true;
        self.last_error = None;
        self.status_message =
            Some(tr(self.language, TextKey::StatusCheckingForUpdates).to_string());
        cx.notify();
        let current_version = env!("CARGO_PKG_VERSION").to_string();
        cx.spawn_in(window, async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    notes_core::check_for_update(&current_version).map_err(|err| err.to_string())
                })
                .await;
            this.update_in(cx, |this, window, cx| {
                this.update_checking = false;
                match result {
                    Ok(Some(update)) => {
                        this.update_available = Some(update.clone());
                        this.begin_install_update(update, window, cx);
                    }
                    Ok(None) => {
                        this.update_available = None;
                        this.status_message = None;
                        this.last_error =
                            Some(tr(this.language, TextKey::StatusNoUpdateToInstall).to_string());
                        cx.notify();
                    }
                    Err(err) => {
                        this.status_message = None;
                        this.last_error = Some(tr_args(
                            this.language,
                            TextKey::StatusUpdateCheckFailed,
                            &[&bounded_update_error(&err)],
                        ));
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn begin_install_update(
        &mut self,
        update: notes_core::AvailableUpdate,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.update_installing {
            return;
        }
        self.update_installing = true;
        self.last_error = None;
        self.status_message = Some(tr(self.language, TextKey::StatusUpdateDownloading).to_string());
        cx.notify();
        cx.spawn_in(window, async move |this, cx| {
            let result =
                cx.background_executor()
                    .spawn(async move {
                        notes_core::install_update(&update).map_err(|err| err.to_string())
                    })
                    .await;
            this.update_in(cx, |this, _window, cx| {
                this.update_installing = false;
                match result {
                    Ok(notes_core::InstallOutcome::RestartRequired { version }) => {
                        this.last_error = None;
                        this.status_message = Some(tr_args(
                            this.language,
                            TextKey::StatusUpdateInstalledRestart,
                            &[&version],
                        ));
                        cx.notify();
                    }
                    Ok(notes_core::InstallOutcome::Downloaded { path, version }) => {
                        let path_text = path.display().to_string();
                        this.last_error = None;
                        this.status_message = Some(tr_args(
                            this.language,
                            TextKey::StatusUpdateDownloadedTo,
                            &[&version, &path_text],
                        ));
                        cx.notify();
                    }
                    Ok(notes_core::InstallOutcome::InstallerStarted { version }) => {
                        this.last_error = None;
                        this.status_message = Some(tr_args(
                            this.language,
                            TextKey::StatusUpdateInstallerStarted,
                            &[&version],
                        ));
                        cx.notify();
                        cx.quit();
                    }
                    Err(err) => {
                        this.status_message = None;
                        this.last_error = Some(tr_args(
                            this.language,
                            TextKey::StatusUpdateInstallFailed,
                            &[&bounded_update_error(&err)],
                        ));
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn create_new_file(
        &mut self,
        dir: PathBuf,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let new_path = dir.join(&name);
        match self.workspace_create_file(&new_path) {
            Ok(()) => {
                self.modal = None;
                self.prompt_input = None;
                self.last_error = None;
                self.refresh_tree(cx);
                self.open_file(new_path, window, cx);
                self.status_message = Some(tr_args(self.language, TextKey::Created, &[&name]));
                cx.notify();
            }
            Err(err) => {
                let error_text = err.to_string();
                self.last_error = Some(tr_args(
                    self.language,
                    TextKey::CouldNotCreate,
                    &[&name, &error_text],
                ));
                cx.notify();
            }
        }
    }

    fn create_new_folder(
        &mut self,
        dir: PathBuf,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let new_path = dir.join(&name);
        match self.workspace_create_dir(&new_path) {
            Ok(()) => {
                self.modal = None;
                self.prompt_input = None;
                self.last_error = None;
                self.refresh_tree(cx);
                let selected = new_path.clone();
                self.tree
                    .update(cx, |tree, cx| tree.set_selected(Some(selected), cx));
                self.update_preview_for_active_tab(cx);
                self.restore_focus(window, cx);
                self.status_message =
                    Some(tr_args(self.language, TextKey::CreatedFolder, &[&name]));
                cx.notify();
            }
            Err(err) => {
                let error_text = err.to_string();
                self.last_error = Some(tr_args(
                    self.language,
                    TextKey::CouldNotCreateFolder,
                    &[&name, &error_text],
                ));
                cx.notify();
            }
        }
    }

    fn rename_path(
        &mut self,
        old_path: PathBuf,
        new_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let new_path = old_path
            .parent()
            .map_or_else(|| PathBuf::from(&new_name), |parent| parent.join(&new_name));
        if new_path == old_path {
            self.close_modal(window, cx);
            return;
        }
        match self.workspace_rename(&old_path, &new_path) {
            Ok(()) => {
                self.rename_open_paths(&old_path, &new_path);
                self.modal = None;
                self.prompt_input = None;
                self.last_error = None;
                self.refresh_tree(cx);
                let selected = new_path.clone();
                self.tree
                    .update(cx, |tree, cx| tree.set_selected(Some(selected), cx));
                self.update_preview_for_active_tab(cx);
                self.restore_focus(window, cx);
                self.status_message =
                    Some(tr_args(self.language, TextKey::RenamedTo, &[&new_name]));
                cx.notify();
            }
            Err(err) => {
                let path_text = old_path.display().to_string();
                let error_text = err.to_string();
                self.last_error = Some(tr_args(
                    self.language,
                    TextKey::CouldNotRename,
                    &[&path_text, &error_text],
                ));
                cx.notify();
            }
        }
    }

    fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::DeleteConfirm { paths }) = self.modal.clone() else {
            return;
        };
        if paths.is_empty() {
            return;
        }
        if paths.iter().any(|path| path.as_os_str().is_empty()) {
            self.last_error = Some(tr(self.language, TextKey::CannotDeleteRoot).to_string());
            cx.notify();
            return;
        }
        let mut deleted = 0usize;
        let mut last_deleted: Option<PathBuf> = None;
        let mut errors = Vec::new();
        for path in &paths {
            match self.workspace_delete(path) {
                Ok(()) => {
                    self.remove_open_paths_under(path);
                    deleted += 1;
                    last_deleted = Some(path.clone());
                }
                Err(err) => {
                    let path_text = path.display().to_string();
                    let error_text = err.to_string();
                    errors.push(tr_args(
                        self.language,
                        TextKey::CouldNotDelete,
                        &[&path_text, &error_text],
                    ));
                }
            }
        }
        if deleted > 0 {
            self.modal = None;
            self.prompt_input = None;
            self.refresh_tree(cx);
            self.sync_tree_selection(cx);
            self.update_preview_for_active_tab(cx);
            self.restore_focus(window, cx);
            self.status_message = Some(if deleted == 1 {
                last_deleted.map_or_else(
                    || tr(self.language, TextKey::DeletedOneItem).to_string(),
                    |path| {
                        let path_text = path.display().to_string();
                        tr_args(self.language, TextKey::DeletedItem, &[&path_text])
                    },
                )
            } else {
                let count = deleted.to_string();
                tr_args(self.language, TextKey::DeletedNItems, &[&count])
            });
        }
        if errors.is_empty() {
            self.last_error = None;
        } else {
            self.last_error = Some(errors.join("; "));
        }
        cx.notify();
    }

    fn open_pdf_merge_dialog(
        &mut self,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let selected = match receiver.await {
                Ok(Ok(paths)) => paths.and_then(|paths| paths.into_iter().next()),
                Ok(Err(err)) => {
                    this.update(cx, |this, cx| {
                        this.last_error = Some(tr_args(
                            this.language,
                            TextKey::PdfMergePickerFailed,
                            &[&err.to_string()],
                        ));
                        cx.notify();
                    })
                    .ok();
                    return;
                }
                Err(_) => {
                    this.update(cx, |this, cx| {
                        this.last_error =
                            Some(tr(this.language, TextKey::PdfMergePickerClosed).to_string());
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            this.update_in(cx, |this, window, cx| {
                if let Some(other) = selected
                    && this.active_path().as_deref() == Some(path.as_path())
                {
                    this.pdf_view.update(cx, |view, cx| {
                        view.merge_pdf(&other, cx);
                    });
                }
                this.restore_focus(window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn add_pdf_note(
        &mut self,
        path: PathBuf,
        page: usize,
        position: (f32, f32),
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let edited = self.pdf_view.update(cx, |view, cx| {
            view.add_note_at(&path, page, position.0, position.1, &text, cx)
        });
        if edited {
            self.modal = None;
            self.prompt_input = None;
            self.last_error = None;
            self.restore_focus(window, cx);
            cx.notify();
        }
    }

    fn add_pdf_text(
        &mut self,
        path: PathBuf,
        page: usize,
        position: (f32, f32),
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let edited = self.pdf_view.update(cx, |view, cx| {
            view.add_text_at(&path, page, position.0, position.1, &text, cx)
        });
        if edited {
            self.modal = None;
            self.prompt_input = None;
            self.last_error = None;
            self.restore_focus(window, cx);
            cx.notify();
        }
    }

    fn confirm_delete_pdf_page(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::DeletePdfPage { path, page }) = self.modal.clone() else {
            return;
        };
        let deleted = self
            .pdf_view
            .update(cx, |view, cx| view.delete_page_at(&path, page, cx));
        if deleted {
            self.modal = None;
            self.prompt_input = None;
            self.last_error = None;
            self.restore_focus(window, cx);
            cx.notify();
        }
    }

    fn on_modal_delete_pdf_page(
        &mut self,
        _: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.confirm_delete_pdf_page(window, cx);
    }

    fn rename_open_paths(&mut self, old_path: &Path, new_path: &Path) {
        let affected: Vec<(PathBuf, PathBuf)> = self
            .tabs
            .iter()
            .filter_map(|tab| {
                if tab.path == old_path {
                    Some((tab.path.clone(), new_path.to_path_buf()))
                } else if let Ok(rest) = tab.path.strip_prefix(old_path) {
                    Some((tab.path.clone(), new_path.join(rest)))
                } else {
                    None
                }
            })
            .collect();
        for (old_tab_path, new_tab_path) in affected {
            for tab in &mut self.tabs {
                if tab.path == old_tab_path {
                    tab.path = new_tab_path.clone();
                    tab.kind = FileKind::from_path(&new_tab_path);
                }
            }
            if let Some(content) = self.saved_contents.remove(&old_tab_path) {
                self.saved_contents.insert(new_tab_path.clone(), content);
            }
            if let Some(editor) = self.editors.remove(&old_tab_path) {
                self.editors.insert(new_tab_path.clone(), editor);
            }
            if let Some(subscription) = self.editor_subscriptions.remove(&old_tab_path) {
                self.editor_subscriptions
                    .insert(new_tab_path.clone(), subscription);
            }
            if let Some(requested) = self.markdown_requested.remove(&old_tab_path) {
                self.markdown_requested
                    .insert(new_tab_path.clone(), requested);
            }
            if let Some(documents) = self.markdown_documents.remove(&old_tab_path) {
                self.markdown_documents
                    .insert(new_tab_path.clone(), documents);
            }
            if let Some(html) = self.html_cache.remove(&old_tab_path) {
                self.html_cache.insert(new_tab_path.clone(), html);
            }
        }
    }

    fn remove_open_paths_under(&mut self, path: &Path) {
        let indices: Vec<usize> = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(_, tab)| tab.path == path || tab.path.starts_with(path))
            .map(|(index, _)| index)
            .collect();
        for index in indices.into_iter().rev() {
            let tab_path = self.tabs[index].path.clone();
            tabs::close_tab(&mut self.tabs, &mut self.active_tab, index);
            self.cleanup_tab_state(&tab_path);
        }
    }

    fn workspace_create_file(&self, path: &Path) -> Result<(), CoreError> {
        match self.workspace.as_ref() {
            Some(workspace) => workspace.create_file(path),
            None => Err(CoreError::NotFound(
                tr(self.language, TextKey::NoFolderIsOpen).to_string(),
            )),
        }
    }

    fn workspace_create_dir(&self, path: &Path) -> Result<(), CoreError> {
        match self.workspace.as_ref() {
            Some(workspace) => workspace.create_dir(path),
            None => Err(CoreError::NotFound(
                tr(self.language, TextKey::NoFolderIsOpen).to_string(),
            )),
        }
    }

    fn workspace_rename(&self, from: &Path, to: &Path) -> Result<(), CoreError> {
        match self.workspace.as_ref() {
            Some(workspace) => workspace.rename(from, to),
            None => Err(CoreError::NotFound(
                tr(self.language, TextKey::NoFolderIsOpen).to_string(),
            )),
        }
    }

    fn workspace_delete(&self, path: &Path) -> Result<(), CoreError> {
        match self.workspace.as_ref() {
            Some(workspace) => workspace.delete(path),
            None => Err(CoreError::NotFound(
                tr(self.language, TextKey::NoFolderIsOpen).to_string(),
            )),
        }
    }

    fn save_tab(&mut self, path: &Path, cx: &App) -> Result<(), String> {
        let Some(editor) = self.editors.get(path) else {
            return Err(tr(self.language, TextKey::CannotEdit).to_string());
        };
        if editor.read(cx).is_read_only() {
            return Err(tr(self.language, TextKey::FileIsReadOnly).to_string());
        }
        let content = editor.read(cx).content().to_string();
        {
            let Some(workspace) = self.workspace.as_ref() else {
                return Err(tr(self.language, TextKey::NoFolderIsOpen).to_string());
            };
            if !save_target_exists(workspace.root(), path) {
                let path_text = path.display().to_string();
                return Err(tr_args(
                    self.language,
                    TextKey::FileNoLongerExists,
                    &[&path_text],
                ));
            }
            workspace
                .write(path, &content)
                .map_err(|err| err.to_string())?;
        }
        self.saved_contents.insert(path.to_path_buf(), content);
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.path == path) {
            tab.dirty = false;
        }
        Ok(())
    }

    fn save_and_close_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::UnsavedCloseTab { path }) = self.modal.clone() else {
            return;
        };
        match self.save_tab(&path, cx) {
            Ok(()) => {
                let index = self.tabs.iter().position(|tab| tab.path == path);
                self.modal = None;
                self.prompt_input = None;
                self.last_error = None;
                if let Some(index) = index {
                    let name = display_name(&path);
                    self.close_tab_at(index, window, cx);
                    self.status_message =
                        Some(tr_args(self.language, TextKey::SavedFile, &[&name]));
                } else {
                    self.restore_focus(window, cx);
                }
                cx.notify();
            }
            Err(err) => {
                let path_text = path.display().to_string();
                let error_text = err.to_string();
                self.last_error = Some(tr_args(
                    self.language,
                    TextKey::CouldNotSave,
                    &[&path_text, &error_text],
                ));
                cx.notify();
            }
        }
    }

    fn discard_and_close_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::UnsavedCloseTab { path }) = self.modal.clone() else {
            return;
        };
        let index = self.tabs.iter().position(|tab| tab.path == path);
        self.modal = None;
        self.prompt_input = None;
        self.last_error = None;
        if let Some(index) = index {
            self.close_tab_at(index, window, cx);
            let name = display_name(&path);
            self.status_message = Some(tr_args(
                self.language,
                TextKey::ClosedWithoutSaving,
                &[&name],
            ));
        } else {
            self.restore_focus(window, cx);
        }
        cx.notify();
    }

    fn save_and_close_bulk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::UnsavedBulkClose { paths }) = self.modal.clone() else {
            return;
        };
        let dirty_paths: Vec<PathBuf> = self
            .tabs
            .iter()
            .filter(|tab| paths.contains(&tab.path) && tab.dirty)
            .map(|tab| tab.path.clone())
            .collect();
        for path in dirty_paths {
            if let Err(err) = self.save_tab(&path, cx) {
                let path_text = path.display().to_string();
                self.last_error = Some(tr_args(
                    self.language,
                    TextKey::CouldNotSave,
                    &[&path_text, &err],
                ));
                cx.notify();
                return;
            }
        }
        self.modal = None;
        self.prompt_input = None;
        self.last_error = None;
        let count = paths.len();
        self.force_close_tab_paths(&paths, window, cx);
        let count_text = count.to_string();
        self.status_message = Some(if count == 1 {
            tr(self.language, TextKey::SavedAndClosedOne).to_string()
        } else {
            tr_args(self.language, TextKey::SavedAndClosedMany, &[&count_text])
        });
        cx.notify();
    }

    fn discard_and_close_bulk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::UnsavedBulkClose { paths }) = self.modal.clone() else {
            return;
        };
        self.modal = None;
        self.prompt_input = None;
        self.last_error = None;
        let count = paths.len();
        self.force_close_tab_paths(&paths, window, cx);
        let count_text = count.to_string();
        self.status_message = Some(if count == 1 {
            tr(self.language, TextKey::ClosedOneWithoutSaving).to_string()
        } else {
            tr_args(
                self.language,
                TextKey::ClosedManyWithoutSaving,
                &[&count_text],
            )
        });
        cx.notify();
    }

    fn save_all_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dirty_paths: Vec<PathBuf> = self
            .tabs
            .iter()
            .filter(|tab| tab.dirty)
            .map(|tab| tab.path.clone())
            .collect();
        for path in dirty_paths {
            if let Err(err) = self.save_tab(&path, cx) {
                let path_text = path.display().to_string();
                self.last_error = Some(tr_args(
                    self.language,
                    TextKey::CouldNotSave,
                    &[&path_text, &err],
                ));
                cx.notify();
                return;
            }
        }
        self.allow_close = true;
        self.modal = None;
        self.prompt_input = None;
        cx.notify();
        window.remove_window();
    }

    fn discard_all_and_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.allow_close = true;
        for tab in &mut self.tabs {
            tab.dirty = false;
        }
        self.modal = None;
        self.prompt_input = None;
        cx.notify();
        window.remove_window();
    }

    fn should_close_window(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.allow_close {
            return true;
        }
        if !self.tabs.iter().any(|tab| tab.dirty) {
            return true;
        }
        if !matches!(self.modal, Some(Modal::UnsavedQuit)) {
            self.discard_palette();
            self.context_menu = None;
            self.modal = Some(Modal::UnsavedQuit);
            self.prompt_input = None;
            self.last_error = None;
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
        false
    }

    // --- Action and click handlers ---------------------------------------

    fn on_open_folder(&mut self, _: &OpenFolder, window: &mut Window, cx: &mut Context<Self>) {
        self.open_folder_dialog(window, cx);
    }

    fn on_save(&mut self, _: &Save, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.active_path() else {
            self.status_message = Some(tr(self.language, TextKey::NoFileIsOpen).to_string());
            self.last_error = None;
            cx.notify();
            return;
        };
        if !self.editors.contains_key(&path) {
            let name = display_name(&path);
            self.status_message = Some(tr_args(self.language, TextKey::CannotEdit, &[&name]));
            self.last_error = None;
            cx.notify();
            return;
        }
        match self.save_tab(&path, cx) {
            Ok(()) => {
                self.last_error = None;
                let name = display_name(&path);
                self.status_message = Some(tr_args(self.language, TextKey::SavedFile, &[&name]));
            }
            Err(err) => {
                let path_text = path.display().to_string();
                self.last_error = Some(tr_args(
                    self.language,
                    TextKey::CouldNotSave,
                    &[&path_text, &err],
                ));
            }
        }
        cx.notify();
    }

    fn on_new_file(&mut self, _: &NewFile, window: &mut Window, cx: &mut Context<Self>) {
        self.start_new_file_prompt(window, cx);
    }

    fn on_close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.active_tab {
            self.request_close_tab(index, window, cx);
        }
    }

    fn on_next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = tabs::next_tab(&self.tabs, self.active_tab);
        self.context_menu = None;
        self.sync_tree_selection(cx);
        self.reset_office_visual_for_navigation(cx);
        self.update_preview_for_active_tab(cx);
        self.restore_focus(window, cx);
        cx.notify();
    }

    fn on_prev_tab(&mut self, _: &PrevTab, window: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = tabs::prev_tab(&self.tabs, self.active_tab);
        self.context_menu = None;
        self.sync_tree_selection(cx);
        self.reset_office_visual_for_navigation(cx);
        self.update_preview_for_active_tab(cx);
        self.restore_focus(window, cx);
        cx.notify();
    }

    fn on_toggle_sidebar(
        &mut self,
        _: &ToggleSidebar,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_visible = !self.sidebar_visible;
        if !self.sidebar_visible {
            self.restore_focus(window, cx);
        }
        cx.notify();
    }

    fn on_toggle_preview(
        &mut self,
        _: &TogglePreview,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preview_visible = !self.preview_visible;
        self.status_message = Some(
            tr(
                self.language,
                if self.preview_visible {
                    TextKey::PreviewShown
                } else {
                    TextKey::PreviewHidden
                },
            )
            .to_string(),
        );
        cx.notify();
    }

    fn on_toggle_theme(&mut self, _: &ToggleTheme, _window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_theme(cx);
    }

    fn on_prompt_submit(&mut self, _: &SubmitPrompt, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette_input.is_some() {
            let Some(item) = self.palette_items.get(self.palette_selected).cloned() else {
                return;
            };
            self.execute_palette_item(item, window, cx);
        } else if self.modal.is_some() {
            self.submit_text_modal(window, cx);
        } else if self.sidebar_view == SidebarView::Search && self.sidebar_visible {
            let Some(first) = self.search_results.first().cloned() else {
                return;
            };
            self.open_search_result(first.path, first.line, window, cx);
        }
    }

    fn on_prompt_cancel(&mut self, _: &CancelPrompt, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette_input.is_some() {
            self.close_palette(window, cx);
        } else if self.modal.is_some() {
            self.close_modal(window, cx);
        } else if self.sidebar_view == SidebarView::Search && self.sidebar_visible {
            if !self.search_query.trim().is_empty() {
                self.clear_search(window, cx);
                let input = self.search_input.clone();
                window.focus(&input.focus_handle(cx), cx);
            } else {
                self.sidebar_view = SidebarView::Files;
                self.restore_focus(window, cx);
                cx.notify();
            }
        }
    }

    fn on_app_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.modal.is_some() || self.palette_input.is_some() || self.context_menu.is_some() {
            return;
        }
        if !matches!(event.keystroke.key.as_str(), "delete" | "backspace") {
            return;
        }
        let is_pdf = self
            .active_tab
            .and_then(|index| self.tabs.get(index))
            .is_some_and(|tab| tab.kind == FileKind::Pdf);
        if !is_pdf || self.pdf_view.read(cx).is_read_only() {
            return;
        }
        if self.pdf_view.read(cx).has_selected_stamp() {
            self.pdf_view
                .update(cx, |view, cx| view.delete_selected_stamp(cx));
        }
    }

    fn on_close_context_menu(
        &mut self,
        _: &CloseContextMenu,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.context_menu.is_some() {
            self.dismiss_context_menu(window, cx);
        } else if self.modal.is_none() && self.palette_input.is_none() {
            self.pdf_view
                .update(cx, |view, cx| view.cancel_interaction(cx));
        }
    }

    fn on_open_palette(&mut self, _: &OpenPalette, window: &mut Window, cx: &mut Context<Self>) {
        self.open_palette(window, cx);
    }

    fn on_focus_search(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<Self>) {
        self.enter_search_view(window, cx);
    }

    fn on_palette_up(&mut self, _: &PaletteUp, _window: &mut Window, cx: &mut Context<Self>) {
        if self.palette_input.is_none() {
            return;
        }
        self.palette_selected =
            palette::previous_selection(self.palette_selected, self.palette_items.len());
        cx.notify();
    }

    fn on_palette_down(&mut self, _: &PaletteDown, _window: &mut Window, cx: &mut Context<Self>) {
        if self.palette_input.is_none() {
            return;
        }
        self.palette_selected =
            palette::next_selection(self.palette_selected, self.palette_items.len());
        cx.notify();
    }

    fn on_files_click(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.is_some() {
            let was_search = self.sidebar_view == SidebarView::Search;
            if self.sidebar_view == SidebarView::Files && self.sidebar_visible {
                self.sidebar_visible = false;
            } else {
                self.sidebar_view = SidebarView::Files;
                self.sidebar_visible = true;
            }
            if !self.sidebar_visible || was_search {
                self.restore_focus(window, cx);
            }
        } else {
            self.last_error = None;
            self.status_message = Some(tr(self.language, TextKey::OpenFolderToBrowse).to_string());
        }
        cx.notify();
    }

    fn on_search_click(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.enter_search_view(window, cx);
    }

    fn on_theme_click(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_theme(cx);
    }

    fn on_welcome_open_click(
        &mut self,
        _: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_folder_dialog(window, cx);
    }

    fn begin_drag(
        &mut self,
        kind: PaneDragKind,
        start_x: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let viewport_width = window.viewport_size().width.as_f32();
        let (start_value, available_width) = match kind {
            PaneDragKind::Sidebar => (
                effective_sidebar_width(self.sidebar_width, viewport_width),
                max_sidebar_width(viewport_width),
            ),
            PaneDragKind::Preview => (
                clamp_preview_ratio(self.preview_ratio),
                preview_split_width(viewport_width, self.sidebar_visible, self.sidebar_width),
            ),
        };
        self.drag = Some(PaneDrag {
            kind,
            start_x,
            start_value,
            available_width,
        });
        cx.notify();
    }

    fn update_drag(&mut self, position_x: Pixels, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else {
            return;
        };
        let delta_x = (position_x - drag.start_x).as_f32();
        match drag.kind {
            PaneDragKind::Sidebar => {
                self.sidebar_width =
                    apply_sidebar_drag(drag.start_value, delta_x, drag.available_width);
            }
            PaneDragKind::Preview => {
                self.preview_ratio =
                    apply_preview_drag(drag.start_value, delta_x, drag.available_width);
            }
        }
        cx.notify();
    }

    fn end_drag(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else {
            return;
        };
        let changed = match drag.kind {
            PaneDragKind::Sidebar => (self.sidebar_width - drag.start_value).abs() > 0.01,
            PaneDragKind::Preview => (self.preview_ratio - drag.start_value).abs() > 0.0001,
        };
        if changed {
            self.config.sidebar_width = self.sidebar_width;
            self.config.preview_ratio = self.preview_ratio;
            if let Err(err) = self.config.save() {
                self.last_error = Some(tr_args(
                    self.language,
                    TextKey::CouldNotSaveConfig,
                    &[&err.to_string()],
                ));
            }
        }
        cx.notify();
    }

    fn render_divider(
        id: &'static str,
        kind: PaneDragKind,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let entity = cx.entity();
        div()
            .id(id)
            .w(px(DIVIDER_WIDTH))
            .h_full()
            .flex_shrink_0()
            .cursor(CursorStyle::ResizeLeftRight)
            .bg(theme.border)
            .hover(move |style| style.bg(theme.accent))
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let entity_down = entity.clone();
                        window.on_mouse_event(
                            move |ev: &MouseDownEvent, phase, event_window, cx| {
                                if phase != DispatchPhase::Bubble
                                    || ev.button != MouseButton::Left
                                    || !bounds.contains(&ev.position)
                                {
                                    return;
                                }
                                entity_down.update(cx, |this, cx| {
                                    this.begin_drag(kind, ev.position.x, event_window, cx);
                                });
                            },
                        );
                        let entity_move = entity.clone();
                        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                            if phase != DispatchPhase::Bubble {
                                return;
                            }
                            if entity_move.read(cx).drag.is_none() {
                                return;
                            }
                            if !ev.dragging() {
                                entity_move.update(cx, |this, cx| this.end_drag(cx));
                                return;
                            }
                            entity_move.update(cx, |this, cx| {
                                this.update_drag(ev.position.x, cx);
                            });
                        });
                        let entity_up = entity.clone();
                        window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                            if phase != DispatchPhase::Bubble || ev.button != MouseButton::Left {
                                return;
                            }
                            if entity_up.read(cx).drag.is_none() {
                                return;
                            }
                            entity_up.update(cx, |this, cx| this.end_drag(cx));
                        });
                    },
                )
                .size_full(),
            )
    }

    fn apply_format_action(
        &mut self,
        action: FormatAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self
            .active_tab
            .and_then(|index| self.tabs.get(index))
            .cloned()
        else {
            return;
        };
        if tab.kind != FileKind::Markdown {
            return;
        }
        let Some(editor) = self.editors.get(&tab.path).cloned() else {
            return;
        };
        window.focus(&editor.focus_handle(cx), cx);
        editor.update(cx, |editor, cx| editor.apply_format(action, window, cx));
        cx.notify();
    }

    fn render_format_toolbar(
        theme: Theme,
        language: Language,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id("format-toolbar")
            .h(px(32.0))
            .w_full()
            .flex_shrink_0()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .px_2()
            .bg(theme.sidebar_bg)
            .border_b_1()
            .border_color(theme.border)
            .overflow_x_scroll()
            .child(format_button(
                "fmt-bold",
                tr(language, TextKey::ToolbarBold),
                FormatAction::Bold,
                theme,
                cx,
            ))
            .child(format_button(
                "fmt-italic",
                tr(language, TextKey::ToolbarItalic),
                FormatAction::Italic,
                theme,
                cx,
            ))
            .child(format_button(
                "fmt-strike",
                tr(language, TextKey::ToolbarStrikethrough),
                FormatAction::Strikethrough,
                theme,
                cx,
            ))
            .child(format_button(
                "fmt-inline-code",
                tr(language, TextKey::ToolbarInlineCode),
                FormatAction::InlineCode,
                theme,
                cx,
            ))
            .child(format_button(
                "fmt-h1",
                "H1",
                FormatAction::Heading1,
                theme,
                cx,
            ))
            .child(format_button(
                "fmt-h2",
                "H2",
                FormatAction::Heading2,
                theme,
                cx,
            ))
            .child(format_button(
                "fmt-h3",
                "H3",
                FormatAction::Heading3,
                theme,
                cx,
            ))
            .child(format_button(
                "fmt-bullet",
                "•",
                FormatAction::BulletList,
                theme,
                cx,
            ))
            .child(format_button(
                "fmt-numbered",
                "1.",
                FormatAction::NumberedList,
                theme,
                cx,
            ))
            .child(format_button(
                "fmt-task",
                "☑",
                FormatAction::TaskList,
                theme,
                cx,
            ))
            .child(format_button(
                "fmt-quote",
                "❝",
                FormatAction::Quote,
                theme,
                cx,
            ))
            .child(format_button(
                "fmt-code-block",
                "```",
                FormatAction::CodeBlock,
                theme,
                cx,
            ))
            .child(format_button(
                "fmt-link",
                tr(language, TextKey::FormatLink),
                FormatAction::Link,
                theme,
                cx,
            ))
    }

    fn render_search_sidebar(&self, theme: Theme, width: f32, cx: &mut Context<Self>) -> Div {
        let query = self.search_query.trim().to_string();
        let summary = search_summary(
            self.language,
            &query,
            self.search_searching,
            self.search_results.len(),
        );
        let rows = self.search_results.iter().enumerate().map(|(index, hit)| {
            let path = hit.path.clone();
            let line = hit.line;
            let snippet = hit.text.trim().to_string();
            let ranges = highlight_ranges(&snippet, &query);
            let highlights = ranges.into_iter().map(|range| {
                (
                    range,
                    HighlightStyle {
                        color: Some(theme.accent.into()),
                        font_weight: Some(FontWeight::SEMIBOLD),
                        ..Default::default()
                    },
                )
            });
            let snippet_text =
                StyledText::new(SharedString::from(snippet)).with_highlights(highlights);
            div()
                .id(SharedString::from(format!("search-result-{index}")))
                .w_full()
                .flex()
                .flex_col()
                .gap_1()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(theme.border)
                .cursor_pointer()
                .hover(move |style| style.bg(theme.hover_bg))
                .child(div().text_xs().text_color(theme.muted_text).child(format!(
                    "{}:{}",
                    path.display(),
                    line
                )))
                .child(
                    div()
                        .w_full()
                        .truncate()
                        .text_sm()
                        .text_color(theme.text)
                        .child(snippet_text),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.open_search_result(path.clone(), line, window, cx);
                }))
        });
        div()
            .w(px(width))
            .h_full()
            .flex()
            .flex_col()
            .bg(theme.sidebar_bg)
            .border_r_1()
            .border_color(theme.border)
            .child(
                div()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted_text)
                    .child(tr(self.language, TextKey::Search)),
            )
            .child(
                div()
                    .px_2()
                    .py_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(self.search_input.clone()),
            )
            .child(
                div()
                    .px_3()
                    .py_1()
                    .text_xs()
                    .text_color(theme.muted_text)
                    .child(summary),
            )
            .child(
                div()
                    .id("search-results")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(rows),
            )
    }

    fn render_palette(&self, theme: Theme, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let input = self.palette_input.as_ref()?.clone();
        let rows = self.palette_items.iter().enumerate().map(|(index, item)| {
            let selected = index == self.palette_selected;
            let item_for_click = item.clone();
            let title = item.title(self.language);
            let detail = item.detail(self.language);
            let row_bg = if selected {
                theme.selection
            } else {
                theme.editor_bg
            };
            div()
                .id(SharedString::from(format!("palette-item-{index}")))
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .px_3()
                .py_2()
                .cursor_pointer()
                .bg(row_bg)
                .hover(move |style| {
                    style.bg(if selected {
                        theme.selection
                    } else {
                        theme.hover_bg
                    })
                })
                .child(div().text_sm().text_color(theme.text).child(title))
                .child(div().text_xs().text_color(theme.muted_text).child(detail))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.palette_selected = index;
                    this.execute_palette_item(item_for_click.clone(), window, cx);
                }))
        });
        let results_base = div()
            .id("palette-results")
            .w_full()
            .max_h(px(320.0))
            .overflow_y_scroll()
            .flex()
            .flex_col();
        let results = if self.palette_items.is_empty() {
            results_base.child(
                div()
                    .px_3()
                    .py_4()
                    .text_sm()
                    .text_color(theme.muted_text)
                    .child(tr(self.language, TextKey::NoMatches)),
            )
        } else {
            results_base.children(rows)
        };
        let card = div()
            .id("palette-panel")
            .key_context("Palette")
            .w(px(560.0))
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.sidebar_bg)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(theme.border)
                    .text_xs()
                    .text_color(theme.muted_text)
                    .child(tr(self.language, TextKey::PaletteGoTo)),
            )
            .child(
                div()
                    .p_3()
                    .border_b_1()
                    .border_color(theme.border)
                    .child(input),
            )
            .child(results);

        Some(
            div()
                .id("palette-backdrop")
                .occlude()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.window_bg.opacity(0.65))
                .on_mouse_down(MouseButton::Left, |_, _, _| {})
                .child(card),
        )
    }

    fn render_context_menu(
        &self,
        theme: Theme,
        viewport_width: f32,
        viewport_height: f32,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let menu = self.context_menu.clone()?;
        let position = context_menu::clamped_menu_position(
            menu.position,
            menu.items.len(),
            viewport_width,
            viewport_height,
        );
        let target = menu.target.clone();
        let items = menu.items.iter().enumerate().map(|(index, item)| {
            let enabled = item.enabled;
            let action = item.action.clone();
            let target = target.clone();
            let text_color = if item.danger {
                theme.danger
            } else if enabled {
                theme.text
            } else {
                theme.muted_text
            };
            let hover_bg = theme.hover_bg;
            let mut row = div()
                .id(SharedString::from(format!("context-item-{index}")))
                .w_full()
                .h(px(context_menu::CONTEXT_MENU_ITEM_HEIGHT))
                .flex()
                .flex_row()
                .items_center()
                .px_3()
                .text_sm()
                .text_color(text_color)
                .child(item.label.clone());
            if item.separator_before {
                row = row.border_t_1().border_color(theme.border).mt_1();
            }
            if enabled {
                row = row
                    .cursor_pointer()
                    .hover(move |style| style.bg(hover_bg))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.context_menu = None;
                        this.execute_context_action(action.clone(), target.clone(), window, cx);
                        cx.notify();
                    }));
            }
            row
        });

        let card = div()
            .id("context-menu")
            .key_context("ContextMenu")
            .occlude()
            .absolute()
            .left(position.x)
            .top(position.y)
            .w(px(context_menu::CONTEXT_MENU_WIDTH))
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.sidebar_bg)
            .shadow_lg()
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Right, |_: &MouseDownEvent, _, _| {})
            .children(items);

        Some(
            div()
                .id("context-menu-overlay")
                .occlude()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .size_full()
                .child(
                    div()
                        .id("context-menu-backdrop")
                        .absolute()
                        .top(px(0.0))
                        .left(px(0.0))
                        .size_full()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _: &MouseDownEvent, window, cx| {
                                this.dismiss_context_menu(window, cx);
                            }),
                        )
                        .on_mouse_down(
                            MouseButton::Right,
                            cx.listener(|this, _: &MouseDownEvent, window, cx| {
                                this.dismiss_context_menu(window, cx);
                            }),
                        ),
                )
                .child(card),
        )
    }

    fn render_modal(&self, theme: Theme, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let modal = self.modal.as_ref()?;
        let language = self.language;
        let (title, message) = match modal {
            Modal::NewFile { dir } => (
                tr(language, TextKey::NewFile).to_string(),
                if dir.as_os_str().is_empty() {
                    tr(language, TextKey::NewFileRootMsg).to_string()
                } else {
                    tr_args(
                        language,
                        TextKey::NewFileInMsg,
                        &[&dir.display().to_string()],
                    )
                },
            ),
            Modal::NewFolder { dir } => (
                tr(language, TextKey::NewFolder).to_string(),
                if dir.as_os_str().is_empty() {
                    tr(language, TextKey::NewFolderRootMsg).to_string()
                } else {
                    tr_args(
                        language,
                        TextKey::NewFolderInMsg,
                        &[&dir.display().to_string()],
                    )
                },
            ),
            Modal::Rename { path } => (
                tr(language, TextKey::Rename).to_string(),
                tr_args(language, TextKey::RenameMsg, &[&path.display().to_string()]),
            ),
            Modal::DeleteConfirm { paths } => {
                let message = match paths.as_slice() {
                    [path] => tr_args(
                        language,
                        TextKey::DeleteItemConfirm,
                        &[&path.display().to_string()],
                    ),
                    _ => tr_args(
                        language,
                        TextKey::DeleteNSelectedConfirm,
                        &[&paths.len().to_string()],
                    ),
                };
                (tr(language, TextKey::Delete).to_string(), message)
            }
            Modal::UnsavedCloseTab { path } => (
                tr(language, TextKey::UnsavedChangesTitle).to_string(),
                tr_args(language, TextKey::UnsavedCloseMsg, &[&display_name(path)]),
            ),
            Modal::UnsavedBulkClose { paths } => {
                let dirty = self
                    .tabs
                    .iter()
                    .filter(|tab| paths.contains(&tab.path) && tab.dirty)
                    .count();
                let message = if dirty == 1 {
                    tr(language, TextKey::UnsavedBulkOneMsg).to_string()
                } else {
                    tr_args(language, TextKey::UnsavedBulkManyMsg, &[&dirty.to_string()])
                };
                (
                    tr(language, TextKey::UnsavedChangesTitle).to_string(),
                    message,
                )
            }
            Modal::UnsavedQuit => (
                tr(language, TextKey::UnsavedChangesTitle).to_string(),
                tr(language, TextKey::UnsavedQuitMsg).to_string(),
            ),
            Modal::DeletePdfPage { page, .. } => (
                tr(language, TextKey::PdfDeleteConfirmTitle).to_string(),
                tr_args(language, TextKey::PdfDeleteConfirmMsg, &[&page.to_string()]),
            ),
            Modal::PdfNote { page, .. } => (
                tr(language, TextKey::PdfNoteTitle).to_string(),
                tr_args(language, TextKey::PdfNotePrompt, &[&page.to_string()]),
            ),
            Modal::PdfText { page, .. } => (
                tr(language, TextKey::PdfTextTitle).to_string(),
                tr_args(language, TextKey::PdfTextPrompt, &[&page.to_string()]),
            ),
            Modal::SyncRemote => (
                tr(language, TextKey::SyncConfigureTitle).to_string(),
                tr(language, TextKey::SyncConfigureMessage).to_string(),
            ),
        };

        let mut card = div()
            .w(px(460.0))
            .p_4()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .bg(theme.sidebar_bg)
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_size(px(18.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(title),
            )
            .child(div().text_sm().text_color(theme.muted_text).child(message));

        if let Some(input) = &self.prompt_input {
            card = card.child(input.clone());
        }
        if let Some(error) = &self.last_error {
            card = card.child(
                div()
                    .text_xs()
                    .text_color(theme.danger)
                    .child(error.clone()),
            );
        }

        let secondary_bg = theme.hover_bg;
        let secondary_hover = theme.selection;
        let secondary_text = theme.text;

        let buttons = match modal {
            Modal::NewFile { .. }
            | Modal::NewFolder { .. }
            | Modal::Rename { .. }
            | Modal::PdfNote { .. }
            | Modal::PdfText { .. }
            | Modal::SyncRemote => div()
                .flex()
                .flex_row()
                .justify_end()
                .gap_2()
                .child(dialog_button(
                    "modal-cancel",
                    tr(language, TextKey::Cancel),
                    secondary_bg,
                    secondary_hover,
                    secondary_text,
                    cx.listener(Self::on_modal_cancel),
                ))
                .child(dialog_button(
                    "modal-confirm",
                    if matches!(modal, Modal::Rename { .. }) {
                        tr(language, TextKey::Rename)
                    } else if matches!(modal, Modal::PdfNote { .. } | Modal::PdfText { .. }) {
                        tr(language, TextKey::AddButton)
                    } else if matches!(modal, Modal::SyncRemote) {
                        tr(language, TextKey::Save)
                    } else {
                        tr(language, TextKey::Create)
                    },
                    theme.accent,
                    theme.accent_hover,
                    theme.accent_text,
                    cx.listener(Self::on_modal_submit),
                )),
            Modal::DeleteConfirm { .. } => div()
                .flex()
                .flex_row()
                .justify_end()
                .gap_2()
                .child(dialog_button(
                    "modal-cancel",
                    tr(language, TextKey::Cancel),
                    secondary_bg,
                    secondary_hover,
                    secondary_text,
                    cx.listener(Self::on_modal_cancel),
                ))
                .child(dialog_button(
                    "modal-delete",
                    tr(language, TextKey::Delete),
                    theme.danger,
                    theme.danger.opacity(0.85),
                    theme.accent_text,
                    cx.listener(Self::on_modal_delete),
                )),
            Modal::DeletePdfPage { .. } => div()
                .flex()
                .flex_row()
                .justify_end()
                .gap_2()
                .child(dialog_button(
                    "modal-cancel",
                    tr(language, TextKey::Cancel),
                    secondary_bg,
                    secondary_hover,
                    secondary_text,
                    cx.listener(Self::on_modal_cancel),
                ))
                .child(dialog_button(
                    "modal-delete-pdf-page",
                    tr(language, TextKey::Delete),
                    theme.danger,
                    theme.danger.opacity(0.85),
                    theme.accent_text,
                    cx.listener(Self::on_modal_delete_pdf_page),
                )),
            Modal::UnsavedCloseTab { .. } => div()
                .flex()
                .flex_row()
                .justify_end()
                .gap_2()
                .child(dialog_button(
                    "modal-cancel",
                    tr(language, TextKey::Cancel),
                    secondary_bg,
                    secondary_hover,
                    secondary_text,
                    cx.listener(Self::on_modal_cancel),
                ))
                .child(dialog_button(
                    "modal-discard",
                    tr(language, TextKey::DontSave),
                    secondary_bg,
                    secondary_hover,
                    secondary_text,
                    cx.listener(Self::on_modal_discard_close),
                ))
                .child(dialog_button(
                    "modal-save",
                    tr(language, TextKey::Save),
                    theme.accent,
                    theme.accent_hover,
                    theme.accent_text,
                    cx.listener(Self::on_modal_save_close),
                )),
            Modal::UnsavedQuit => div()
                .flex()
                .flex_row()
                .justify_end()
                .gap_2()
                .child(dialog_button(
                    "modal-cancel",
                    tr(language, TextKey::Cancel),
                    secondary_bg,
                    secondary_hover,
                    secondary_text,
                    cx.listener(Self::on_modal_cancel),
                ))
                .child(dialog_button(
                    "modal-discard",
                    tr(language, TextKey::DiscardAll),
                    secondary_bg,
                    secondary_hover,
                    secondary_text,
                    cx.listener(Self::on_modal_discard_quit),
                ))
                .child(dialog_button(
                    "modal-save",
                    tr(language, TextKey::SaveAll),
                    theme.accent,
                    theme.accent_hover,
                    theme.accent_text,
                    cx.listener(Self::on_modal_save_quit),
                )),
            Modal::UnsavedBulkClose { .. } => div()
                .flex()
                .flex_row()
                .justify_end()
                .gap_2()
                .child(dialog_button(
                    "modal-cancel",
                    tr(language, TextKey::Cancel),
                    secondary_bg,
                    secondary_hover,
                    secondary_text,
                    cx.listener(Self::on_modal_cancel),
                ))
                .child(dialog_button(
                    "modal-discard",
                    tr(language, TextKey::DiscardAll),
                    secondary_bg,
                    secondary_hover,
                    secondary_text,
                    cx.listener(Self::on_modal_discard_bulk),
                ))
                .child(dialog_button(
                    "modal-save",
                    tr(language, TextKey::SaveAll),
                    theme.accent,
                    theme.accent_hover,
                    theme.accent_text,
                    cx.listener(Self::on_modal_save_bulk),
                )),
        };
        card = card.child(buttons);

        Some(
            div()
                .id("modal-backdrop")
                .occlude()
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(theme.window_bg.opacity(0.65))
                .on_mouse_down(MouseButton::Left, |_, _, _| {})
                .child(card),
        )
    }

    fn on_modal_cancel(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.close_modal(window, cx);
    }

    fn on_modal_submit(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.submit_text_modal(window, cx);
    }

    fn on_modal_delete(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.confirm_delete(window, cx);
    }

    fn on_modal_save_close(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.save_and_close_tab(window, cx);
    }

    fn on_modal_discard_close(
        &mut self,
        _: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.discard_and_close_tab(window, cx);
    }

    fn on_modal_save_bulk(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.save_and_close_bulk(window, cx);
    }

    fn on_modal_discard_bulk(
        &mut self,
        _: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.discard_and_close_bulk(window, cx);
    }

    fn on_modal_save_quit(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.save_all_and_close(window, cx);
    }

    fn on_modal_discard_quit(
        &mut self,
        _: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.discard_all_and_close(window, cx);
    }
}

fn context_new_target_dir(selection: &[PathBuf], primary: &Path, is_dir: bool) -> PathBuf {
    if selection.len() == 1 && is_dir {
        primary.to_path_buf()
    } else {
        primary
            .parent()
            .map_or_else(PathBuf::new, Path::to_path_buf)
    }
}

fn format_button(
    id: &'static str,
    label: &'static str,
    action: FormatAction,
    theme: Theme,
    cx: &mut Context<AppShell>,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .px_2()
        .py_1()
        .rounded_sm()
        .cursor_pointer()
        .text_xs()
        .text_color(theme.text)
        .hover(move |style| style.bg(theme.hover_bg))
        .child(label)
        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
            this.apply_format_action(action, window, cx);
        }))
}

const MAX_UPDATE_ERROR_CHARS: usize = 300;

fn bounded_update_error(text: &str) -> String {
    let cleaned: String = text
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= MAX_UPDATE_ERROR_CHARS {
        return trimmed.to_string();
    }
    let mut output: String = trimmed.chars().take(MAX_UPDATE_ERROR_CHARS - 1).collect();
    output.push('…');
    output
}

fn sync_status_message(language: Language, status: &SyncStatus) -> String {
    if !status.is_repo {
        return tr(language, TextKey::SyncStatusNotRepo).to_string();
    }
    let Some(remote) = status.remote.as_deref() else {
        return tr(language, TextKey::SyncStatusNotConfigured).to_string();
    };
    let repo_label = tr(language, TextKey::SyncRepoLabel);
    let branch = status.branch.clone().unwrap_or_else(|| "-".to_string());
    let dirty = tr(
        language,
        if status.dirty {
            TextKey::SyncDirtyYes
        } else {
            TextKey::SyncDirtyNo
        },
    );
    let ahead = status.ahead.to_string();
    let behind = status.behind.to_string();
    tr_args(
        language,
        TextKey::SyncStatusSummary,
        &[repo_label, &branch, remote, dirty, &ahead, &behind],
    )
}

fn open_error_message(language: Language, path: &Path, err: &CoreError) -> String {
    let path_text = path.display().to_string();
    match err {
        CoreError::BinaryFile(_) => tr_args(language, TextKey::FileNotText, &[&path_text]),
        CoreError::TooLarge(_) => tr_args(language, TextKey::FileTooLarge, &[&path_text]),
        CoreError::NotFound(_) => tr_args(language, TextKey::FileNoLongerExists, &[&path_text]),
        CoreError::OutsideWorkspace(_) => {
            tr_args(language, TextKey::FileOutsideWorkspace, &[&path_text])
        }
        CoreError::PdfToolMissing(tool) => tr_args(language, TextKey::PdfPreviewRequires, &[tool]),
        _ => tr_args(
            language,
            TextKey::CouldNotOpen,
            &[&path_text, &err.to_string()],
        ),
    }
}

static EXPORT_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn plain_text_document(content: &str) -> Document {
    let normalized = content.replace("\r\n", "\n").replace('\r', "\n");
    let mut blocks = Vec::new();
    for paragraph in normalized.split("\n\n") {
        let lines: Vec<&str> = paragraph
            .lines()
            .filter(|line| !line.trim().is_empty())
            .collect();
        if lines.is_empty() {
            continue;
        }
        let mut inlines = Vec::new();
        for (index, line) in lines.iter().enumerate() {
            if index > 0 {
                inlines.push(Inline::LineBreak);
            }
            inlines.push(Inline::Text((*line).to_string()));
        }
        blocks.push(Block::Paragraph(inlines));
    }
    Document::new(blocks)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExportFormat {
    Pdf,
    Docx,
    Pptx,
    Xlsx,
    Csv,
}

impl ExportFormat {
    fn extension(self) -> &'static str {
        match self {
            Self::Pdf => "pdf",
            Self::Docx => "docx",
            Self::Pptx => "pptx",
            Self::Xlsx => "xlsx",
            Self::Csv => "csv",
        }
    }

    fn error_key(self) -> TextKey {
        match self {
            Self::Pdf => TextKey::ExportFailed,
            Self::Docx => TextKey::ExportDocxFailed,
            Self::Pptx => TextKey::ExportPptxFailed,
            Self::Xlsx => TextKey::ExportXlsxFailed,
            Self::Csv => TextKey::ExportCsvFailed,
        }
    }

    fn unsupported_key(self) -> TextKey {
        match self {
            Self::Pdf => TextKey::ExportUnsupported,
            Self::Docx => TextKey::ExportDocxUnsupported,
            Self::Pptx => TextKey::ExportPptxUnsupported,
            Self::Xlsx => TextKey::ExportXlsxUnsupported,
            Self::Csv => TextKey::ExportCsvUnsupported,
        }
    }

    fn suggested_name(self, path: &Path) -> String {
        let stem = path
            .file_stem()
            .filter(|stem| !stem.is_empty())
            .map_or_else(
                || "export".to_string(),
                |stem| stem.to_string_lossy().into_owned(),
            );
        format!("{stem}.{}", self.extension())
    }

    fn ensure_extension(self, mut path: PathBuf) -> PathBuf {
        let extension = self.extension();
        if path
            .extension()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.eq_ignore_ascii_case(extension))
        {
            return path;
        }
        let mut name = path
            .file_name()
            .map(|name| name.to_os_string())
            .unwrap_or_else(|| "export".into());
        name.push(".");
        name.push(extension);
        path.set_file_name(name);
        path
    }
}

fn write_export_atomic(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = dest
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = dest.file_name().map_or_else(
        || "export.pdf".to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    let pid = std::process::id();
    let counter = EXPORT_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(".{file_name}.tmp.{pid}.{counter}"));
    let result = (|| -> std::io::Result<()> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temp, dest)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

fn save_target_exists(workspace_root: &Path, path: &Path) -> bool {
    workspace_root.join(path).is_file()
}

fn display_name(path: &Path) -> String {
    path.file_name().map_or_else(
        || path.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

fn tab_title(tab: &Tab) -> String {
    display_name(&tab.path)
}

fn placeholder_note(kind: FileKind, language: Language) -> &'static str {
    match kind {
        FileKind::Markdown | FileKind::Plain => tr(language, TextKey::PlaceholderEditorUnavailable),
        FileKind::Html => tr(language, TextKey::PlaceholderHtmlUnavailable),
        FileKind::Pdf => tr(language, TextKey::PlaceholderPdfUnavailable),
        FileKind::Docx | FileKind::Xlsx | FileKind::Pptx | FileKind::Csv => {
            tr(language, TextKey::PlaceholderOfficeUnavailable)
        }
    }
}

fn dialog_button(
    id: &'static str,
    label: &'static str,
    bg: Rgba,
    hover_bg: Rgba,
    text_color: Rgba,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_sm()
        .cursor_pointer()
        .bg(bg)
        .text_color(text_color)
        .text_sm()
        .hover(move |style| style.bg(hover_bg))
        .child(label)
        .on_click(on_click)
}

impl Render for AppShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let viewport_width = window.viewport_size().width.as_f32();
        let viewport_height = window.viewport_size().height.as_f32();
        let sidebar_width = effective_sidebar_width(self.sidebar_width, viewport_width);
        let workspace_root = self
            .workspace
            .as_ref()
            .map(|workspace| workspace.root().to_path_buf());
        let active_tab = self.active_tab;

        let files_active = workspace_root.is_some()
            && self.sidebar_visible
            && self.sidebar_view == SidebarView::Files;
        let files_color = if files_active {
            theme.accent
        } else {
            theme.muted_text
        };
        let files_bg = if files_active {
            theme.hover_bg
        } else {
            theme.activity_bar_bg
        };
        let search_active = workspace_root.is_some()
            && self.sidebar_visible
            && self.sidebar_view == SidebarView::Search;
        let search_color = if search_active {
            theme.accent
        } else {
            theme.muted_text
        };
        let search_bg = if search_active {
            theme.hover_bg
        } else {
            theme.activity_bar_bg
        };

        let activity_bar = div()
            .w(px(ACTIVITY_BAR_WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .py_2()
            .gap_2()
            .bg(theme.activity_bar_bg)
            .border_r_1()
            .border_color(theme.border)
            .child(
                div()
                    .id("activity-files")
                    .w_full()
                    .h(px(36.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(18.0))
                    .text_color(files_color)
                    .bg(files_bg)
                    .hover(move |style| style.bg(theme.hover_bg))
                    .child("▤")
                    .on_click(cx.listener(Self::on_files_click)),
            )
            .child(
                div()
                    .id("activity-search")
                    .w_full()
                    .h(px(36.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(18.0))
                    .text_color(search_color)
                    .bg(search_bg)
                    .hover(move |style| style.bg(theme.hover_bg))
                    .child("⌕")
                    .on_click(cx.listener(Self::on_search_click)),
            )
            .child(div().flex_1())
            .child(
                div()
                    .id("activity-theme")
                    .w_full()
                    .h(px(36.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(18.0))
                    .text_color(theme.muted_text)
                    .hover(move |style| style.bg(theme.hover_bg))
                    .child("◐")
                    .on_click(cx.listener(Self::on_theme_click)),
            )
            .child(
                div()
                    .id("activity-language")
                    .w_full()
                    .h(px(36.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.muted_text)
                    .hover(move |style| style.bg(theme.hover_bg))
                    .child(SharedString::from(
                        self.language.code().to_ascii_uppercase(),
                    ))
                    .on_click(cx.listener(Self::on_language_click)),
            );

        let sidebar = if let (Some(root), true) = (&workspace_root, self.sidebar_visible) {
            match self.sidebar_view {
                SidebarView::Search => Some(self.render_search_sidebar(theme, sidebar_width, cx)),
                SidebarView::Files => {
                    let folder_name = root.file_name().map_or_else(
                        || root.display().to_string(),
                        |name| name.to_string_lossy().into_owned(),
                    );
                    Some(
                        div()
                            .w(px(sidebar_width))
                            .h_full()
                            .flex()
                            .flex_col()
                            .bg(theme.sidebar_bg)
                            .border_r_1()
                            .border_color(theme.border)
                            .child(
                                div()
                                    .px_3()
                                    .py_2()
                                    .border_b_1()
                                    .border_color(theme.border)
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.muted_text)
                                    .child(folder_name),
                            )
                            .child(div().flex_1().min_h(px(0.0)).child(self.tree.clone())),
                    )
                }
            }
        } else {
            None
        };

        let tab_bar = div()
            .id("tab-bar")
            .h(px(36.0))
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .bg(theme.tab_bar_bg)
            .border_b_1()
            .border_color(theme.border)
            .overflow_x_scroll()
            .children(self.tabs.iter().enumerate().map(|(index, tab)| {
                let is_active = active_tab == Some(index);
                let tab_bg = if is_active {
                    theme.tab_active_bg
                } else {
                    theme.tab_inactive_bg
                };
                let tab_text = if is_active {
                    theme.text
                } else {
                    theme.muted_text
                };
                let title = tab_title(tab);
                let tab_id = SharedString::from(format!("tab-{index}-{title}"));
                let close_id = SharedString::from(format!("tab-close-{index}"));
                let tab_row_id = SharedString::from(format!("tab-row-{index}"));
                let right_click_path = tab.path.clone();

                div()
                    .id(tab_row_id)
                    .flex()
                    .flex_row()
                    .items_center()
                    .h_full()
                    .flex_shrink_0()
                    .bg(tab_bg)
                    .border_r_1()
                    .border_color(theme.border)
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                            this.open_tab_context_menu(
                                right_click_path.clone(),
                                event.position,
                                cx,
                            );
                        }),
                    )
                    .child(
                        div()
                            .id(tab_id)
                            .h_full()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .px_3()
                            .cursor_pointer()
                            .text_sm()
                            .text_color(tab_text)
                            .hover(move |style| style.bg(theme.hover_bg))
                            .child(title)
                            .when(tab.dirty, |element| {
                                element.child(
                                    div().w(px(6.0)).h(px(6.0)).rounded_full().bg(theme.accent),
                                )
                            })
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.activate_tab(index, window, cx);
                            })),
                    )
                    .child(
                        div()
                            .id(close_id)
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .px_2()
                            .cursor_pointer()
                            .text_sm()
                            .text_color(theme.muted_text)
                            .hover(move |style| style.bg(theme.hover_bg))
                            .child("×")
                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                                this.request_close_tab(index, window, cx);
                            })),
                    )
            }));

        let content_base = div().flex_1().min_h(px(0.0)).w_full().bg(theme.editor_bg);
        let content = if let Some(index) = active_tab {
            if let Some(tab) = self.tabs.get(index) {
                let show_office_visual = office_visual_tab_matches(
                    tab.kind,
                    &tab.path,
                    self.office_visual
                        .as_ref()
                        .map(|visual| visual.source.as_path()),
                );
                if tab.kind == FileKind::Pdf || show_office_visual {
                    content_base.flex().flex_col().child(
                        div()
                            .flex_1()
                            .min_h(px(0.0))
                            .w_full()
                            .child(self.pdf_view.clone()),
                    )
                } else if matches!(
                    tab.kind,
                    FileKind::Docx
                        | FileKind::Xlsx
                        | FileKind::Pptx
                        | FileKind::Html
                        | FileKind::Csv
                ) {
                    content_base.flex().flex_col().child(
                        div()
                            .flex_1()
                            .min_h(px(0.0))
                            .w_full()
                            .child(self.preview.clone()),
                    )
                } else if let Some(editor) = self.editors.get(&tab.path) {
                    let editor = editor.clone();
                    let format_toolbar = if tab.kind == FileKind::Markdown {
                        Some(Self::render_format_toolbar(theme, self.language, cx))
                    } else {
                        None
                    };
                    if tab.kind == FileKind::Markdown && self.preview_visible {
                        let ratio = clamp_preview_ratio(self.preview_ratio);
                        content_base
                            .flex()
                            .flex_row()
                            .child(
                                div()
                                    .flex_basis(px(0.0))
                                    .flex_grow(ratio)
                                    .flex_shrink(0.0)
                                    .min_w(px(0.0))
                                    .min_h(px(0.0))
                                    .h_full()
                                    .flex()
                                    .flex_col()
                                    .children(format_toolbar)
                                    .child(div().flex_1().min_h(px(0.0)).w_full().child(editor)),
                            )
                            .child(Self::render_divider(
                                "preview-divider",
                                PaneDragKind::Preview,
                                theme,
                                cx,
                            ))
                            .child(
                                div()
                                    .flex_basis(px(0.0))
                                    .flex_grow(1.0 - ratio)
                                    .flex_shrink(0.0)
                                    .min_w(px(0.0))
                                    .min_h(px(0.0))
                                    .h_full()
                                    .child(self.preview.clone()),
                            )
                    } else {
                        content_base
                            .flex()
                            .flex_col()
                            .children(format_toolbar)
                            .child(div().flex_1().min_h(px(0.0)).w_full().child(editor))
                    }
                } else {
                    content_base
                        .flex()
                        .flex_col()
                        .p_8()
                        .gap_3()
                        .child(
                            div()
                                .text_2xl()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.heading)
                                .child(tab_title(tab)),
                        )
                        .child(div().text_sm().text_color(theme.muted_text).child(format!(
                            "{} · {}",
                            tab.path.display(),
                            tab.kind.label(self.language)
                        )))
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme.text)
                                .child(placeholder_note(tab.kind, self.language)),
                        )
                }
            } else {
                content_base
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(theme.muted_text)
                    .child(tr(self.language, TextKey::StatusNoFileOpen))
            }
        } else {
            content_base
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme.muted_text)
                .child(tr(self.language, TextKey::StatusNoFileOpen))
        };

        let welcome = div()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .bg(theme.editor_bg)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_4()
            .child(
                div()
                    .text_3xl()
                    .font_weight(FontWeight::BOLD)
                    .text_color(theme.text)
                    .child(tr(self.language, TextKey::AppTitle)),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_text)
                    .child(tr(self.language, TextKey::WelcomeTagline)),
            )
            .child(
                div()
                    .id("welcome-open-folder")
                    .px_4()
                    .py_2()
                    .rounded_md()
                    .bg(theme.accent)
                    .text_color(theme.accent_text)
                    .text_sm()
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .hover(move |style| style.bg(theme.accent_hover))
                    .child(tr(self.language, TextKey::OpenFolder))
                    .on_click(cx.listener(Self::on_welcome_open_click)),
            );

        let main_column = if workspace_root.is_some() {
            div()
                .flex_1()
                .h_full()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(tab_bar)
                .child(content)
        } else {
            div()
                .flex_1()
                .h_full()
                .min_w(px(0.0))
                .flex()
                .flex_col()
                .child(welcome)
        };

        let sidebar_divider = if workspace_root.is_some() && self.sidebar_visible {
            Some(Self::render_divider(
                "sidebar-divider",
                PaneDragKind::Sidebar,
                theme,
                cx,
            ))
        } else {
            None
        };

        let body = div()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .flex()
            .flex_row()
            .child(activity_bar)
            .children(sidebar)
            .children(sidebar_divider)
            .child(main_column);

        let root_label = workspace_root.as_ref().map_or_else(
            || tr(self.language, TextKey::NoFolderOpen).to_string(),
            |root| root.display().to_string(),
        );
        let active_label = active_tab
            .and_then(|index| self.tabs.get(index))
            .map(|tab| {
                let mut label =
                    format!("{} ({})", tab.path.display(), tab.kind.label(self.language));
                if let Some(editor) = self.editors.get(&tab.path) {
                    let editor = editor.read(cx);
                    let (line, col) = editor.cursor_position();
                    let line = line.to_string();
                    let col = col.to_string();
                    label.push_str(&tr_args(
                        self.language,
                        TextKey::StatusCursorSuffix,
                        &[&line, &col],
                    ));
                    if editor.is_read_only() {
                        label.push_str(tr(self.language, TextKey::StatusReadOnlySuffix));
                    }
                }
                if (tab.kind == FileKind::Pdf
                    || office_visual_tab_matches(
                        tab.kind,
                        &tab.path,
                        self.office_visual
                            .as_ref()
                            .map(|visual| visual.source.as_path()),
                    ))
                    && let Some(pdf_status) = self.pdf_view.read(cx).status_label()
                {
                    label.push_str(&format!(" · {pdf_status}"));
                }
                if tab.dirty {
                    label.push_str(tr(self.language, TextKey::StatusModifiedSuffix));
                }
                label
            });
        let modifier = if cfg!(target_os = "macos") {
            "⌘"
        } else {
            "Ctrl+"
        };
        let search_label = if self.sidebar_view == SidebarView::Search && self.sidebar_visible {
            Some(search_summary(
                self.language,
                self.search_query.trim(),
                self.search_searching,
                self.search_results.len(),
            ))
        } else {
            None
        };
        let sidebar_state = if self.sidebar_visible {
            tr(self.language, TextKey::SidebarOn)
        } else {
            tr(self.language, TextKey::SidebarOff)
        };
        let preview_state = if self.preview_visible {
            tr(self.language, TextKey::PreviewOn)
        } else {
            tr(self.language, TextKey::PreviewOff)
        };
        let hints = tr_args(
            self.language,
            TextKey::StatusHints,
            &[modifier, sidebar_state, preview_state],
        );
        let message = if let Some(error) = &self.last_error {
            Some((
                tr_args(self.language, TextKey::StatusError, &[error]),
                theme.status_error,
            ))
        } else {
            self.status_message
                .as_ref()
                .map(|status| (status.clone(), theme.status_text))
        };

        let status_bar = div()
            .h(px(24.0))
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .gap_4()
            .px_3()
            .bg(theme.status_bar_bg)
            .text_xs()
            .text_color(theme.status_text)
            .child(root_label)
            .children(active_label)
            .children(search_label)
            .child(div().flex_1())
            .child(hints)
            .children(message.map(|(text, color)| div().text_color(color).child(text)));

        let overlay = if self.modal.is_some() {
            self.render_modal(theme, cx)
        } else if self.palette_input.is_some() {
            self.render_palette(theme, cx)
        } else {
            None
        };
        let context_menu_overlay = if overlay.is_none() {
            self.render_context_menu(theme, viewport_width, viewport_height, cx)
        } else {
            None
        };

        div()
            .id("app-shell")
            .key_context("Notes")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_app_key_down))
            .on_action(cx.listener(Self::on_open_folder))
            .on_action(cx.listener(Self::on_save))
            .on_action(cx.listener(Self::on_new_file))
            .on_action(cx.listener(Self::on_close_tab))
            .on_action(cx.listener(Self::on_next_tab))
            .on_action(cx.listener(Self::on_prev_tab))
            .on_action(cx.listener(Self::on_toggle_sidebar))
            .on_action(cx.listener(Self::on_toggle_preview))
            .on_action(cx.listener(Self::on_toggle_theme))
            .on_action(cx.listener(Self::on_open_palette))
            .on_action(cx.listener(Self::on_focus_search))
            .on_action(cx.listener(Self::on_palette_up))
            .on_action(cx.listener(Self::on_palette_down))
            .on_action(cx.listener(Self::on_prompt_submit))
            .on_action(cx.listener(Self::on_prompt_cancel))
            .on_action(cx.listener(Self::on_close_context_menu))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.window_bg)
            .text_color(theme.text)
            .text_sm()
            .child(body)
            .child(status_bar)
            .children(overlay)
            .children(context_menu_overlay)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn save_target_exists_requires_regular_file() {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root =
            std::env::temp_dir().join(format!("notes-app-save-test-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("dir")).expect("create temp root");

        let path = Path::new("note.md");
        assert!(!save_target_exists(&root, path));
        fs::write(root.join(path), "x").expect("write temp file");
        assert!(save_target_exists(&root, path));
        assert!(!save_target_exists(&root, Path::new("dir")));
        fs::remove_file(root.join(path)).expect("remove temp file");
        assert!(!save_target_exists(&root, path));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn sidebar_drag_applies_delta_and_clamps_to_bounds() {
        assert_eq!(apply_sidebar_drag(240.0, 50.0, 600.0), 290.0);
        assert_eq!(apply_sidebar_drag(240.0, -500.0, 600.0), 140.0);
        assert_eq!(apply_sidebar_drag(240.0, 1000.0, 400.0), 400.0);
        assert_eq!(apply_sidebar_drag(240.0, 1000.0, 9999.0), 600.0);
        assert_eq!(apply_sidebar_drag(f32::NAN, 10.0, 600.0), 250.0);
    }

    #[test]
    fn preview_drag_applies_ratio_delta_and_clamps() {
        assert_eq!(apply_preview_drag(0.5, 0.0, 800.0), 0.5);
        assert!((apply_preview_drag(0.5, 80.0, 800.0) - 0.6).abs() < 1e-6);
        assert_eq!(apply_preview_drag(0.5, -1000.0, 800.0), 0.15);
        assert_eq!(apply_preview_drag(0.5, 1000.0, 800.0), 0.85);
        assert_eq!(apply_preview_drag(0.5, 100.0, 0.0), 0.5);
    }

    #[test]
    fn office_visual_matching_requires_office_kind_and_same_tab_path() {
        let path = Path::new("docs/report.docx");
        assert!(office_visual_tab_matches(
            FileKind::Docx,
            path,
            Some(Path::new("docs/report.docx"))
        ));
        assert!(office_visual_tab_matches(
            FileKind::Xlsx,
            Path::new("book.xlsx"),
            Some(Path::new("book.xlsx"))
        ));
        assert!(office_visual_tab_matches(
            FileKind::Pptx,
            Path::new("deck.pptx"),
            Some(Path::new("deck.pptx"))
        ));
        assert!(!office_visual_tab_matches(
            FileKind::Csv,
            path,
            Some(Path::new("docs/report.docx"))
        ));
        assert!(!office_visual_tab_matches(
            FileKind::Docx,
            path,
            Some(Path::new("other.docx"))
        ));
        assert!(!office_visual_tab_matches(FileKind::Docx, path, None));
        assert!(supports_office_visual_preview(FileKind::Docx));
        assert!(supports_office_visual_preview(FileKind::Xlsx));
        assert!(supports_office_visual_preview(FileKind::Pptx));
        assert!(!supports_office_visual_preview(FileKind::Csv));
        assert!(!supports_office_visual_preview(FileKind::Pdf));
    }

    #[test]
    fn pdf_export_uses_office_conversion_only_for_office_sources() {
        assert!(pdf_export_uses_office_conversion(
            FileKind::Docx,
            ExportFormat::Pdf
        ));
        assert!(pdf_export_uses_office_conversion(
            FileKind::Xlsx,
            ExportFormat::Pdf
        ));
        assert!(pdf_export_uses_office_conversion(
            FileKind::Pptx,
            ExportFormat::Pdf
        ));
        assert!(!pdf_export_uses_office_conversion(
            FileKind::Markdown,
            ExportFormat::Pdf
        ));
        assert!(!pdf_export_uses_office_conversion(
            FileKind::Html,
            ExportFormat::Pdf
        ));
        assert!(!pdf_export_uses_office_conversion(
            FileKind::Csv,
            ExportFormat::Pdf
        ));
        assert!(!pdf_export_uses_office_conversion(
            FileKind::Plain,
            ExportFormat::Pdf
        ));
        assert!(!pdf_export_uses_office_conversion(
            FileKind::Pdf,
            ExportFormat::Pdf
        ));
        for format in [
            ExportFormat::Docx,
            ExportFormat::Pptx,
            ExportFormat::Xlsx,
            ExportFormat::Csv,
        ] {
            assert!(!pdf_export_uses_office_conversion(FileKind::Docx, format));
            assert!(!pdf_export_uses_office_conversion(FileKind::Xlsx, format));
            assert!(!pdf_export_uses_office_conversion(FileKind::Pptx, format));
        }
    }

    #[test]
    fn valid_pdf_bytes_require_header_and_non_empty() {
        assert!(is_valid_pdf_bytes(b"%PDF-1.7\n"));
        assert!(!is_valid_pdf_bytes(b""));
        assert!(!is_valid_pdf_bytes(b"%PDF"));
        assert!(!is_valid_pdf_bytes(b"not a pdf"));
    }

    #[test]
    fn office_conversion_starts_automatically_once_per_active_tab_state() {
        let path = Path::new("docs/report.docx");
        assert!(should_start_office_conversion(
            FileKind::Docx,
            path,
            None,
            None,
            None
        ));
        assert!(should_start_office_conversion(
            FileKind::Xlsx,
            Path::new("book.xlsx"),
            Some(Path::new("docs/report.docx")),
            None,
            None
        ));
        assert!(!should_start_office_conversion(
            FileKind::Docx,
            path,
            Some(path),
            None,
            None
        ));
        assert!(!should_start_office_conversion(
            FileKind::Docx,
            path,
            None,
            Some(path),
            None
        ));
        assert!(!should_start_office_conversion(
            FileKind::Docx,
            path,
            None,
            None,
            Some(path)
        ));
        assert!(!should_start_office_conversion(
            FileKind::Csv,
            Path::new("data.csv"),
            None,
            None,
            None
        ));
        assert!(!should_start_office_conversion(
            FileKind::Pdf,
            Path::new("doc.pdf"),
            None,
            None,
            None
        ));
    }

    #[test]
    fn sidebar_and_split_width_clamps_keep_main_area_usable() {
        assert_eq!(max_sidebar_width(1100.0), 600.0);
        assert_eq!(max_sidebar_width(700.0), 331.0);
        assert_eq!(max_sidebar_width(300.0), 140.0);
        assert_eq!(effective_sidebar_width(500.0, 700.0), 331.0);
        assert_eq!(effective_sidebar_width(50.0, 1100.0), 140.0);
        assert_eq!(preview_split_width(1100.0, false, 240.0), 1051.0);
        assert_eq!(preview_split_width(1100.0, true, 240.0), 806.0);
    }

    #[test]
    fn context_new_target_dir_uses_dir_or_parent() {
        let paths = vec![PathBuf::from("docs")];
        assert_eq!(
            context_new_target_dir(&paths, Path::new("docs"), true),
            PathBuf::from("docs")
        );
        assert_eq!(
            context_new_target_dir(&paths, Path::new("docs/a.md"), false),
            PathBuf::from("docs")
        );
        let multi = vec![PathBuf::from("docs/a.md"), PathBuf::from("b.md")];
        assert_eq!(
            context_new_target_dir(&multi, Path::new("docs/a.md"), false),
            PathBuf::from("docs")
        );
        assert_eq!(
            context_new_target_dir(&multi, Path::new("root.txt"), false),
            PathBuf::new()
        );
    }

    #[test]
    fn export_helpers_build_plain_documents_and_pdf_names() {
        let document = plain_text_document("First line\nsecond line\n\nSecond paragraph\r\n\r\n");
        assert_eq!(document.blocks.len(), 2);
        assert_eq!(
            document.blocks[0],
            Block::Paragraph(vec![
                Inline::Text("First line".to_string()),
                Inline::LineBreak,
                Inline::Text("second line".to_string()),
            ])
        );
        assert_eq!(
            document.blocks[1],
            Block::Paragraph(vec![Inline::Text("Second paragraph".to_string())])
        );
        assert_eq!(
            ExportFormat::Pdf.suggested_name(Path::new("notes/todo.md")),
            "todo.pdf"
        );
        assert_eq!(
            ExportFormat::Docx.suggested_name(Path::new("notes/todo.md")),
            "todo.docx"
        );
        assert_eq!(
            ExportFormat::Pptx.suggested_name(Path::new("notes/todo.md")),
            "todo.pptx"
        );
        assert_eq!(
            ExportFormat::Xlsx.suggested_name(Path::new("notes/todo.md")),
            "todo.xlsx"
        );
        assert_eq!(
            ExportFormat::Csv.suggested_name(Path::new("notes/todo.md")),
            "todo.csv"
        );
        assert_eq!(
            ExportFormat::Pdf.ensure_extension(PathBuf::from("/tmp/out")),
            PathBuf::from("/tmp/out.pdf")
        );
        assert_eq!(
            ExportFormat::Pdf.ensure_extension(PathBuf::from("/tmp/out.PDF")),
            PathBuf::from("/tmp/out.PDF")
        );
        assert_eq!(
            ExportFormat::Pdf.ensure_extension(PathBuf::from("/tmp/out.txt")),
            PathBuf::from("/tmp/out.txt.pdf")
        );
        assert_eq!(
            ExportFormat::Docx.ensure_extension(PathBuf::from("/tmp/out")),
            PathBuf::from("/tmp/out.docx")
        );
        assert_eq!(
            ExportFormat::Docx.ensure_extension(PathBuf::from("/tmp/out.DOCX")),
            PathBuf::from("/tmp/out.DOCX")
        );
        assert_eq!(
            ExportFormat::Docx.ensure_extension(PathBuf::from("/tmp/out.txt")),
            PathBuf::from("/tmp/out.txt.docx")
        );
        assert_eq!(
            ExportFormat::Pptx.ensure_extension(PathBuf::from("/tmp/out")),
            PathBuf::from("/tmp/out.pptx")
        );
        assert_eq!(
            ExportFormat::Pptx.ensure_extension(PathBuf::from("/tmp/out.PPTX")),
            PathBuf::from("/tmp/out.PPTX")
        );
        assert_eq!(
            ExportFormat::Pptx.ensure_extension(PathBuf::from("/tmp/out.txt")),
            PathBuf::from("/tmp/out.txt.pptx")
        );
        assert_eq!(
            ExportFormat::Xlsx.ensure_extension(PathBuf::from("/tmp/out")),
            PathBuf::from("/tmp/out.xlsx")
        );
        assert_eq!(
            ExportFormat::Xlsx.ensure_extension(PathBuf::from("/tmp/out.XLSX")),
            PathBuf::from("/tmp/out.XLSX")
        );
        assert_eq!(
            ExportFormat::Xlsx.ensure_extension(PathBuf::from("/tmp/out.txt")),
            PathBuf::from("/tmp/out.txt.xlsx")
        );
        assert_eq!(
            ExportFormat::Csv.ensure_extension(PathBuf::from("/tmp/out")),
            PathBuf::from("/tmp/out.csv")
        );
        assert_eq!(
            ExportFormat::Csv.ensure_extension(PathBuf::from("/tmp/out.CSV")),
            PathBuf::from("/tmp/out.CSV")
        );
        assert_eq!(
            ExportFormat::Csv.ensure_extension(PathBuf::from("/tmp/out.txt")),
            PathBuf::from("/tmp/out.txt.csv")
        );
    }

    #[test]
    fn export_atomic_write_replaces_target_and_cleans_temp_files() {
        let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("notes-app-export-test-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp dir");
        let dest = dir.join("out.pdf");
        write_export_atomic(&dest, b"first").expect("write");
        write_export_atomic(&dest, b"second").expect("replace");
        assert_eq!(fs::read(&dest).expect("read"), b"second");
        let entries: Vec<_> = fs::read_dir(&dir)
            .expect("read dir")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["out.pdf".to_string()]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_error_messages_are_user_facing() {
        let path = Path::new("note.bin");
        let binary = open_error_message(
            Language::English,
            path,
            &CoreError::BinaryFile("x".to_string()),
        );
        assert!(binary.contains("not a text file"));
        assert!(binary.contains("binary"));

        let large = open_error_message(
            Language::English,
            path,
            &CoreError::TooLarge("x".to_string()),
        );
        assert!(large.contains("too large"));
        assert!(large.contains("2 MB"));

        let missing = open_error_message(
            Language::English,
            path,
            &CoreError::NotFound("x".to_string()),
        );
        assert!(missing.contains("File no longer exists"));

        let outside = open_error_message(
            Language::English,
            path,
            &CoreError::OutsideWorkspace("x".to_string()),
        );
        assert!(outside.contains("outside the workspace"));

        let pdf = open_error_message(
            Language::English,
            path,
            &CoreError::PdfToolMissing("pdftoppm".to_string()),
        );
        assert!(pdf.contains("pdftoppm"));
        assert!(pdf.contains("poppler-utils"));
    }

    #[test]
    fn sync_status_messages_cover_unconfigured_repo_and_summary() {
        let no_repo = SyncStatus {
            is_repo: false,
            branch: None,
            remote: None,
            dirty: false,
            ahead: 0,
            behind: 0,
        };
        assert_eq!(
            sync_status_message(Language::English, &no_repo),
            "Not a git repository"
        );
        let unconfigured = SyncStatus {
            is_repo: true,
            branch: Some("main".to_string()),
            remote: None,
            dirty: false,
            ahead: 0,
            behind: 0,
        };
        assert_eq!(
            sync_status_message(Language::German, &unconfigured),
            "Synchronisierung nicht konfiguriert"
        );
        let configured = SyncStatus {
            is_repo: true,
            branch: Some("main".to_string()),
            remote: Some("https://example.com/notes.git".to_string()),
            dirty: true,
            ahead: 2,
            behind: 3,
        };
        let english = sync_status_message(Language::English, &configured);
        assert!(english.contains("Branch: main"));
        assert!(english.contains("Remote: https://example.com/notes.git"));
        assert!(english.contains("Dirty: yes"));
        assert!(english.contains("Ahead: 2"));
        assert!(english.contains("Behind: 3"));
        let german = sync_status_message(Language::German, &configured);
        assert!(german.contains("Geändert: ja"));
        assert!(german.contains("Voraus: 2"));
        assert!(german.contains("Zurück: 3"));
    }

    #[test]
    fn update_errors_are_flattened_and_bounded() {
        assert_eq!(bounded_update_error("  simple error  "), "simple error");
        assert_eq!(bounded_update_error("line\nbreak\ttext"), "line break text");
        let long = "x".repeat(MAX_UPDATE_ERROR_CHARS + 50);
        let bounded = bounded_update_error(&long);
        assert_eq!(bounded.chars().count(), MAX_UPDATE_ERROR_CHARS);
        assert!(bounded.ends_with('…'));
    }
}
