//! Top-level application shell entity.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    App, ClickEvent, Context, Div, Entity, FocusHandle, Focusable, FontWeight, HighlightStyle,
    IntoElement, MouseButton, PathPromptOptions, Render, Rgba, SharedString, Stateful, StyledText,
    Subscription, Window, div, px,
};
use notes_core::{CoreError, Document, SearchHit, Workspace, parse_html, parse_markdown};

use crate::config::Config;
use crate::editor::{Editor, EditorEvent, EditorSyntax, PromptInput};
use crate::keymap::{
    CancelPrompt, CloseTab, FocusSearch, NewFile, NextTab, OpenFolder, OpenPalette, PaletteDown,
    PaletteUp, PrevTab, Save, SubmitPrompt, TogglePreview, ToggleSidebar, ToggleTheme,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SidebarView {
    Files,
    Search,
}

#[derive(Clone, Debug)]
enum Modal {
    NewFile { dir: PathBuf },
    NewFolder { dir: PathBuf },
    Rename { path: PathBuf },
    DeleteConfirm { path: PathBuf },
    UnsavedCloseTab { path: PathBuf },
    UnsavedQuit,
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
    markdown_requested: HashMap<PathBuf, String>,
    markdown_documents: HashMap<PathBuf, (String, Document)>,
    html_cache: HashMap<PathBuf, Result<Document, String>>,
    theme_kind: ThemeKind,
    theme: Theme,
    config: Config,
    sidebar_visible: bool,
    sidebar_view: SidebarView,
    preview_visible: bool,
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
    prompt_input: Option<Entity<PromptInput>>,
    allow_close: bool,
    focus_handle: FocusHandle,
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
        let tree = cx.new(|_| FileTree::new(theme));
        let tree_subscription = cx.subscribe_in(
            &tree,
            window,
            |this, _tree, event: &FileTreeEvent, window, cx| {
                this.on_tree_event(event, window, cx);
            },
        );
        let preview = cx.new(|cx| Preview::new(theme, cx));
        let pdf_view = cx.new(|cx| PdfView::new(theme, cx));
        let preview_subscription = cx.subscribe_in(
            &preview,
            window,
            |this, _preview, event: &PreviewEvent, _window, cx| match event {
                PreviewEvent::LinkClicked(url) => {
                    this.last_error = None;
                    this.status_message = Some(format!("Link: {url}"));
                    cx.notify();
                }
            },
        );
        let pdf_subscription = cx.subscribe_in(
            &pdf_view,
            window,
            |this, _pdf_view, event: &PdfViewEvent, _window, cx| match event {
                PdfViewEvent::Error(message) => {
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
            markdown_requested: HashMap::new(),
            markdown_documents: HashMap::new(),
            html_cache: HashMap::new(),
            theme_kind: config.theme,
            theme,
            config,
            sidebar_visible: true,
            sidebar_view: SidebarView::Files,
            preview_visible: true,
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
            prompt_input: None,
            allow_close: false,
            focus_handle,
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
                shell.status_message = Some(format!("Last folder not found: {}", folder.display()));
            }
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
        self.reset_preview(cx);
        self.clear_pdf_view(cx);
        self.modal = None;
        self.prompt_input = None;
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
        self.status_message = Some(format!("Opened {}", root.display()));
        self.config.last_folder = Some(root);
        self.config.theme = self.theme_kind;
        if let Err(err) = self.config.save() {
            self.last_error = Some(format!("Could not save config: {err}"));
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
            FileTreeEvent::Error(message) => {
                self.last_error = Some(message.clone());
                cx.notify();
            }
        }
    }

    fn open_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.tabs.iter().position(|tab| tab.path == path) {
            self.active_tab = Some(index);
            let selected = path.clone();
            self.tree
                .update(cx, |tree, cx| tree.set_selected(Some(selected), cx));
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
                self.last_error = Some("Open a folder before opening files".to_string());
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
                        self.last_error = Some(open_error_message(&path, &err));
                        cx.notify();
                        return;
                    }
                },
                Err(err) => {
                    self.last_error = Some(open_error_message(&path, &err));
                    cx.notify();
                    return;
                }
            }
        } else {
            String::new()
        };
        if read_only {
            self.status_message = Some(format!(
                "Opened read-only: {} is larger than 2 MB",
                display_name(&path)
            ));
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
                |this, editor: &Entity<Editor>, _event: &EditorEvent, _window, cx| {
                    this.on_editor_changed(editor, cx);
                },
            );
            self.editors.insert(path.clone(), editor);
            self.editor_subscriptions.insert(path.clone(), subscription);
            self.saved_contents.insert(path, content);
        }

        self.last_error = None;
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
                        let message = format!("Could not parse {}: {err}", request_path.display());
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
            self.reset_preview(cx);
            self.clear_pdf_view(cx);
            return;
        };
        let Some(tab) = self
            .active_tab
            .and_then(|index| self.tabs.get(index))
            .cloned()
        else {
            self.reset_preview(cx);
            self.clear_pdf_view(cx);
            return;
        };
        match tab.kind {
            FileKind::Markdown => {
                self.clear_pdf_view(cx);
                let Some(editor) = self.editors.get(&tab.path) else {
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
                self.clear_pdf_view(cx);
                self.load_html_preview(tab.path.clone(), cx);
            }
            FileKind::Pdf => {
                self.reset_preview(cx);
                self.pdf_view.update(cx, |pdf_view, cx| {
                    pdf_view.load(tab.path.clone(), root, cx);
                });
                cx.notify();
            }
            FileKind::Plain => {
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
                        Ok(content) => parse_html(&content)
                            .map_err(|err| format!("Could not parse {}: {err}", path.display())),
                        Err(err) => Err(open_error_message(&path, &err)),
                    },
                    None => Err("No folder is open".to_string()),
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
            self.last_error = Some("Open a folder to search".to_string());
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
                        this.last_error = Some(format!("Search failed: {err}"));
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
            self.status_message = Some("Open a folder to search".to_string());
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
        let items = palette::filter_palette(&self.palette_query, &self.palette_files);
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
                    self.status_message = Some(if self.preview_visible {
                        "Preview pane shown".to_string()
                    } else {
                        "Preview pane hidden".to_string()
                    });
                    cx.notify();
                }
            },
        }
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
        self.sync_tree_selection(cx);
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
        self.editors.remove(&path);
        self.editor_subscriptions.remove(&path);
        self.saved_contents.remove(&path);
        self.markdown_requested.remove(&path);
        self.markdown_documents.remove(&path);
        self.html_cache.remove(&path);
        self.sync_tree_selection(cx);
        if was_active {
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
            self.last_error = Some(format!("Could not save config: {err}"));
        } else {
            self.last_error = None;
            self.status_message = Some(format!("Theme: {}", self.theme_kind.display_name()));
        }
        cx.notify();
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
                        this.last_error = Some(format!("Could not open folder picker: {err}"));
                        cx.notify();
                    })
                    .ok();
                    return;
                }
                Err(_) => {
                    this.update(cx, |this, cx| {
                        this.last_error = Some("Folder picker closed unexpectedly".to_string());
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
                self.last_error = Some(format!("Could not list files: {err}"));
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
            self.status_message = Some("Open a folder first".to_string());
            self.last_error = None;
            cx.notify();
            return;
        }
        let dir = self.target_dir_for_new(cx);
        self.open_text_modal(Modal::NewFile { dir }, "", window, cx);
    }

    fn start_new_folder_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace.is_none() {
            self.status_message = Some("Open a folder first".to_string());
            self.last_error = None;
            cx.notify();
            return;
        }
        let dir = self.target_dir_for_new(cx);
        self.open_text_modal(Modal::NewFolder { dir }, "", window, cx);
    }

    fn start_rename_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(node) = self.tree.read(cx).selected_node().cloned() else {
            self.last_error = None;
            self.status_message = Some("Select a file or folder to rename".to_string());
            cx.notify();
            return;
        };
        if node.path.as_os_str().is_empty() {
            self.last_error = Some("Cannot rename the workspace root".to_string());
            cx.notify();
            return;
        }
        let name = node
            .path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        self.open_text_modal(Modal::Rename { path: node.path }, &name, window, cx);
    }

    fn start_delete_confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.tree.read(cx).selected_path().map(Path::to_path_buf) else {
            self.last_error = None;
            self.status_message = Some("Select a file or folder to delete".to_string());
            cx.notify();
            return;
        };
        if path.as_os_str().is_empty() {
            self.last_error = Some("Cannot delete the workspace root".to_string());
            cx.notify();
            return;
        }
        self.open_confirm_modal(Modal::DeleteConfirm { path }, window, cx);
    }

    fn open_text_modal(
        &mut self,
        modal: Modal,
        initial: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.discard_palette();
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
        if name.is_empty() {
            self.last_error = Some("Name cannot be empty".to_string());
            cx.notify();
            return;
        }
        match modal {
            Modal::NewFile { dir } => self.create_new_file(dir, name, window, cx),
            Modal::NewFolder { dir } => self.create_new_folder(dir, name, window, cx),
            Modal::Rename { path } => self.rename_path(path, name, window, cx),
            Modal::DeleteConfirm { .. } | Modal::UnsavedCloseTab { .. } | Modal::UnsavedQuit => {}
        }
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
                self.status_message = Some(format!("Created {name}"));
                cx.notify();
            }
            Err(err) => {
                self.last_error = Some(format!("Could not create {name}: {err}"));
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
                self.status_message = Some(format!("Created folder {name}"));
                cx.notify();
            }
            Err(err) => {
                self.last_error = Some(format!("Could not create folder {name}: {err}"));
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
                self.status_message = Some(format!("Renamed to {new_name}"));
                cx.notify();
            }
            Err(err) => {
                self.last_error = Some(format!("Could not rename {}: {err}", old_path.display()));
                cx.notify();
            }
        }
    }

    fn confirm_delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Modal::DeleteConfirm { path }) = self.modal.clone() else {
            return;
        };
        if path.as_os_str().is_empty() {
            self.last_error = Some("Cannot delete the workspace root".to_string());
            cx.notify();
            return;
        }
        match self.workspace_delete(&path) {
            Ok(()) => {
                self.remove_open_paths_under(&path);
                self.modal = None;
                self.prompt_input = None;
                self.last_error = None;
                self.refresh_tree(cx);
                self.sync_tree_selection(cx);
                self.update_preview_for_active_tab(cx);
                self.restore_focus(window, cx);
                self.status_message = Some(format!("Deleted {}", path.display()));
                cx.notify();
            }
            Err(err) => {
                self.last_error = Some(format!("Could not delete {}: {err}", path.display()));
                cx.notify();
            }
        }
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
            self.editors.remove(&tab_path);
            self.editor_subscriptions.remove(&tab_path);
            self.saved_contents.remove(&tab_path);
            self.markdown_requested.remove(&tab_path);
            self.markdown_documents.remove(&tab_path);
            self.html_cache.remove(&tab_path);
        }
    }

    fn workspace_create_file(&self, path: &Path) -> Result<(), CoreError> {
        match self.workspace.as_ref() {
            Some(workspace) => workspace.create_file(path),
            None => Err(CoreError::NotFound("no folder is open".to_string())),
        }
    }

    fn workspace_create_dir(&self, path: &Path) -> Result<(), CoreError> {
        match self.workspace.as_ref() {
            Some(workspace) => workspace.create_dir(path),
            None => Err(CoreError::NotFound("no folder is open".to_string())),
        }
    }

    fn workspace_rename(&self, from: &Path, to: &Path) -> Result<(), CoreError> {
        match self.workspace.as_ref() {
            Some(workspace) => workspace.rename(from, to),
            None => Err(CoreError::NotFound("no folder is open".to_string())),
        }
    }

    fn workspace_delete(&self, path: &Path) -> Result<(), CoreError> {
        match self.workspace.as_ref() {
            Some(workspace) => workspace.delete(path),
            None => Err(CoreError::NotFound("no folder is open".to_string())),
        }
    }

    fn save_tab(&mut self, path: &Path, cx: &App) -> Result<(), String> {
        let Some(editor) = self.editors.get(path) else {
            return Err("this file is not editable".to_string());
        };
        if editor.read(cx).is_read_only() {
            return Err("File is read-only".to_string());
        }
        let content = editor.read(cx).content().to_string();
        {
            let Some(workspace) = self.workspace.as_ref() else {
                return Err("no folder is open".to_string());
            };
            if !save_target_exists(workspace.root(), path) {
                return Err(format!("File no longer exists: {}", path.display()));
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
                    self.status_message = Some(format!("Saved {name}"));
                } else {
                    self.restore_focus(window, cx);
                }
                cx.notify();
            }
            Err(err) => {
                self.last_error = Some(format!("Could not save {}: {err}", path.display()));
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
            self.status_message = Some(format!("Closed {} without saving", display_name(&path)));
        } else {
            self.restore_focus(window, cx);
        }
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
                self.last_error = Some(format!("Could not save {}: {err}", path.display()));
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
            self.status_message = Some("No file is open".to_string());
            self.last_error = None;
            cx.notify();
            return;
        };
        if !self.editors.contains_key(&path) {
            self.status_message = Some(format!("{} cannot be edited", display_name(&path)));
            self.last_error = None;
            cx.notify();
            return;
        }
        match self.save_tab(&path, cx) {
            Ok(()) => {
                self.last_error = None;
                self.status_message = Some(format!("Saved {}", display_name(&path)));
            }
            Err(err) => {
                self.last_error = Some(format!("Could not save {}: {err}", path.display()));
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
        self.sync_tree_selection(cx);
        self.update_preview_for_active_tab(cx);
        self.restore_focus(window, cx);
        cx.notify();
    }

    fn on_prev_tab(&mut self, _: &PrevTab, window: &mut Window, cx: &mut Context<Self>) {
        self.active_tab = tabs::prev_tab(&self.tabs, self.active_tab);
        self.sync_tree_selection(cx);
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
        self.status_message = Some(if self.preview_visible {
            "Preview pane shown".to_string()
        } else {
            "Preview pane hidden".to_string()
        });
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
            self.status_message = Some("Open a folder to browse files".to_string());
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

    fn on_new_file_click(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.start_new_file_prompt(window, cx);
    }

    fn on_new_folder_click(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.start_new_folder_prompt(window, cx);
    }

    fn on_rename_click(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.start_rename_prompt(window, cx);
    }

    fn on_delete_click(&mut self, _: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.start_delete_confirm(window, cx);
    }

    fn render_search_sidebar(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let query = self.search_query.trim().to_string();
        let summary = search_summary(&query, self.search_searching, self.search_results.len());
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
            .w(px(320.0))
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
                    .child("Search"),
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
            let title = item.title();
            let detail = item.detail();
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
                    .child("No matches"),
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
                    .child("Go to file or run a command"),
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

    fn render_modal(&self, theme: Theme, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let modal = self.modal.as_ref()?;
        let (title, message) = match modal {
            Modal::NewFile { dir } => (
                "New File".to_string(),
                if dir.as_os_str().is_empty() {
                    "Create a new file in the workspace root.".to_string()
                } else {
                    format!("Create a new file in {}.", dir.display())
                },
            ),
            Modal::NewFolder { dir } => (
                "New Folder".to_string(),
                if dir.as_os_str().is_empty() {
                    "Create a new folder in the workspace root.".to_string()
                } else {
                    format!("Create a new folder in {}.", dir.display())
                },
            ),
            Modal::Rename { path } => (
                "Rename".to_string(),
                format!("Rename \"{}\".", path.display()),
            ),
            Modal::DeleteConfirm { path } => (
                "Delete".to_string(),
                format!("Delete \"{}\"? This cannot be undone.", path.display()),
            ),
            Modal::UnsavedCloseTab { path } => (
                "Unsaved Changes".to_string(),
                format!(
                    "\"{}\" has unsaved changes. Save before closing?",
                    display_name(path)
                ),
            ),
            Modal::UnsavedQuit => (
                "Unsaved Changes".to_string(),
                "You have unsaved changes. Save all changes before quitting?".to_string(),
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
            Modal::NewFile { .. } | Modal::NewFolder { .. } | Modal::Rename { .. } => div()
                .flex()
                .flex_row()
                .justify_end()
                .gap_2()
                .child(dialog_button(
                    "modal-cancel",
                    "Cancel",
                    secondary_bg,
                    secondary_hover,
                    secondary_text,
                    cx.listener(Self::on_modal_cancel),
                ))
                .child(dialog_button(
                    "modal-confirm",
                    if matches!(modal, Modal::Rename { .. }) {
                        "Rename"
                    } else {
                        "Create"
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
                    "Cancel",
                    secondary_bg,
                    secondary_hover,
                    secondary_text,
                    cx.listener(Self::on_modal_cancel),
                ))
                .child(dialog_button(
                    "modal-delete",
                    "Delete",
                    theme.danger,
                    theme.danger.opacity(0.85),
                    theme.accent_text,
                    cx.listener(Self::on_modal_delete),
                )),
            Modal::UnsavedCloseTab { .. } => div()
                .flex()
                .flex_row()
                .justify_end()
                .gap_2()
                .child(dialog_button(
                    "modal-cancel",
                    "Cancel",
                    secondary_bg,
                    secondary_hover,
                    secondary_text,
                    cx.listener(Self::on_modal_cancel),
                ))
                .child(dialog_button(
                    "modal-discard",
                    "Don't Save",
                    secondary_bg,
                    secondary_hover,
                    secondary_text,
                    cx.listener(Self::on_modal_discard_close),
                ))
                .child(dialog_button(
                    "modal-save",
                    "Save",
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
                    "Cancel",
                    secondary_bg,
                    secondary_hover,
                    secondary_text,
                    cx.listener(Self::on_modal_cancel),
                ))
                .child(dialog_button(
                    "modal-discard",
                    "Discard All",
                    secondary_bg,
                    secondary_hover,
                    secondary_text,
                    cx.listener(Self::on_modal_discard_quit),
                ))
                .child(dialog_button(
                    "modal-save",
                    "Save All",
                    theme.accent,
                    theme.accent_hover,
                    theme.accent_text,
                    cx.listener(Self::on_modal_save_quit),
                )),
        };
        card = card.child(buttons);

        Some(
            div()
                .id("modal-backdrop")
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

fn open_error_message(path: &Path, err: &CoreError) -> String {
    match err {
        CoreError::BinaryFile(_) => {
            format!("{} is not a text file (binary data)", path.display())
        }
        CoreError::TooLarge(_) => {
            format!("{} is too large to open (limit 2 MB)", path.display())
        }
        CoreError::NotFound(_) => format!("File no longer exists: {}", path.display()),
        CoreError::OutsideWorkspace(_) => {
            format!("{} is outside the workspace", path.display())
        }
        CoreError::PdfToolMissing(tool) => {
            format!("PDF preview requires {tool} (poppler-utils). Install it to view PDFs.")
        }
        _ => format!("Could not open {}: {err}", path.display()),
    }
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

fn placeholder_note(kind: FileKind) -> &'static str {
    match kind {
        FileKind::Markdown | FileKind::Plain => "Editor unavailable.",
        FileKind::Html => "HTML preview unavailable.",
        FileKind::Pdf => "PDF preview unavailable.",
    }
}

fn sidebar_button(
    id: &'static str,
    label: &'static str,
    theme: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    div()
        .id(id)
        .px_1()
        .py_1()
        .rounded_sm()
        .cursor_pointer()
        .text_xs()
        .text_color(theme.muted_text)
        .hover(move |style| style.bg(theme.hover_bg))
        .child(label)
        .on_click(on_click)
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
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
            .w(px(44.0))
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
            );

        let sidebar = if let (Some(root), true) = (&workspace_root, self.sidebar_visible) {
            match self.sidebar_view {
                SidebarView::Search => Some(self.render_search_sidebar(theme, cx)),
                SidebarView::Files => {
                    let folder_name = root.file_name().map_or_else(
                        || root.display().to_string(),
                        |name| name.to_string_lossy().into_owned(),
                    );
                    Some(
                        div()
                            .w(px(260.0))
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
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_1()
                                    .px_2()
                                    .py_1()
                                    .border_b_1()
                                    .border_color(theme.border)
                                    .child(sidebar_button(
                                        "sidebar-new-file",
                                        "New File",
                                        theme,
                                        cx.listener(Self::on_new_file_click),
                                    ))
                                    .child(sidebar_button(
                                        "sidebar-new-folder",
                                        "New Folder",
                                        theme,
                                        cx.listener(Self::on_new_folder_click),
                                    ))
                                    .child(sidebar_button(
                                        "sidebar-rename",
                                        "Rename",
                                        theme,
                                        cx.listener(Self::on_rename_click),
                                    ))
                                    .child(sidebar_button(
                                        "sidebar-delete",
                                        "Delete",
                                        theme,
                                        cx.listener(Self::on_delete_click),
                                    )),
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

                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .h_full()
                    .flex_shrink_0()
                    .bg(tab_bg)
                    .border_r_1()
                    .border_color(theme.border)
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
                if tab.kind == FileKind::Pdf {
                    content_base.flex().flex_col().child(
                        div()
                            .flex_1()
                            .min_h(px(0.0))
                            .w_full()
                            .child(self.pdf_view.clone()),
                    )
                } else if tab.kind == FileKind::Html {
                    content_base.flex().flex_col().child(
                        div()
                            .flex_1()
                            .min_h(px(0.0))
                            .w_full()
                            .child(self.preview.clone()),
                    )
                } else if let Some(editor) = self.editors.get(&tab.path) {
                    let editor = editor.clone();
                    if tab.kind == FileKind::Markdown && self.preview_visible {
                        content_base
                            .flex()
                            .flex_row()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .min_h(px(0.0))
                                    .h_full()
                                    .child(editor),
                            )
                            .child(div().w(px(1.0)).h_full().bg(theme.border))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .min_h(px(0.0))
                                    .h_full()
                                    .child(self.preview.clone()),
                            )
                    } else {
                        content_base
                            .flex()
                            .flex_col()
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
                            tab.kind.label()
                        )))
                        .child(
                            div()
                                .text_sm()
                                .text_color(theme.text)
                                .child(placeholder_note(tab.kind)),
                        )
                }
            } else {
                content_base
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(theme.muted_text)
                    .child("No file open — choose a file from the sidebar.")
            }
        } else {
            content_base
                .flex()
                .items_center()
                .justify_center()
                .text_color(theme.muted_text)
                .child("No file open — choose a file from the sidebar.")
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
                    .child("Notes"),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_text)
                    .child("Open a folder to browse and edit your notes."),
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
                    .child("Open Folder")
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

        let body = div()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .flex()
            .flex_row()
            .child(activity_bar)
            .children(sidebar)
            .child(main_column);

        let root_label = workspace_root.as_ref().map_or_else(
            || "No folder open".to_string(),
            |root| root.display().to_string(),
        );
        let active_label = active_tab
            .and_then(|index| self.tabs.get(index))
            .map(|tab| {
                let mut label = format!("{} ({})", tab.path.display(), tab.kind.label());
                if let Some(editor) = self.editors.get(&tab.path) {
                    let editor = editor.read(cx);
                    let (line, col) = editor.cursor_position();
                    label.push_str(&format!(" · Ln {line}, Col {col}"));
                    if editor.is_read_only() {
                        label.push_str(" · read-only");
                    }
                }
                if tab.kind == FileKind::Pdf
                    && let Some(pdf_status) = self.pdf_view.read(cx).status_label()
                {
                    label.push_str(&format!(" · {pdf_status}"));
                }
                if tab.dirty {
                    label.push_str(" · modified");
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
                self.search_query.trim(),
                self.search_searching,
                self.search_results.len(),
            ))
        } else {
            None
        };
        let hints = format!(
            "{modifier}B {} · {modifier}E {}",
            if self.sidebar_visible {
                "Sidebar on"
            } else {
                "Sidebar off"
            },
            if self.preview_visible {
                "Preview on"
            } else {
                "Preview off"
            }
        );
        let message = if let Some(error) = &self.last_error {
            Some((format!("Error: {error}"), theme.status_error))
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

        div()
            .id("app-shell")
            .key_context("Notes")
            .track_focus(&self.focus_handle)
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
    fn open_error_messages_are_user_facing() {
        let path = Path::new("note.bin");
        let binary = open_error_message(path, &CoreError::BinaryFile("x".to_string()));
        assert!(binary.contains("not a text file"));
        assert!(binary.contains("binary"));

        let large = open_error_message(path, &CoreError::TooLarge("x".to_string()));
        assert!(large.contains("too large"));
        assert!(large.contains("2 MB"));

        let missing = open_error_message(path, &CoreError::NotFound("x".to_string()));
        assert!(missing.contains("File no longer exists"));

        let outside = open_error_message(path, &CoreError::OutsideWorkspace("x".to_string()));
        assert!(outside.contains("outside the workspace"));

        let pdf = open_error_message(path, &CoreError::PdfToolMissing("pdftoppm".to_string()));
        assert!(pdf.contains("pdftoppm"));
        assert!(pdf.contains("poppler-utils"));
    }
}
