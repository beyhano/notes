//! PDF viewer entity: background page count/rasterization, navigation, zoom, and rendering.

use std::path::{Path, PathBuf};

use gpui::prelude::*;
use gpui::{
    AnyElement, App, BorderStyle, Bounds, ClickEvent, Context, CursorStyle, DispatchPhase, Div,
    EventEmitter, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PathBuilder, Pixels, Point, Render, Stateful, StyledImage, Window, canvas, div, fill, img,
    outline, point, px, size,
};
use notes_core::{
    CoreError, DEFAULT_DPI, MAX_DPI, MIN_DPI, PdfEditSession, PdfRenderer, PdfTextStamp, RectKind,
    clamp_dpi, page_count,
};

use crate::i18n::{Language, TextKey, tr, tr_args};
use crate::theme::Theme;

pub const ZOOM_STEP: u32 = 25;

/// Events emitted by the PDF viewer so the shell can surface errors and
/// status updates outside the pane.
#[derive(Clone, Debug, PartialEq)]
pub enum PdfViewEvent {
    /// A page rendered successfully.
    Loaded {
        page: usize,
        page_count: usize,
        dpi: u32,
    },
    /// Loading, rendering, or editing failed; contains a user-facing message.
    Error(String),
    /// The viewer was cleared or switched to a non-PDF tab.
    Cleared,
    /// The user requested deleting a page (confirmation is handled by the shell).
    RequestDeletePage { path: PathBuf, page: usize },
    /// The user requested merging another PDF into this one.
    RequestMerge { path: PathBuf },
    /// The user placed a sticky note at normalized page coordinates.
    RequestNote {
        path: PathBuf,
        page: usize,
        x: f32,
        y: f32,
    },
    /// The user placed a text stamp at normalized page coordinates.
    RequestText {
        path: PathBuf,
        page: usize,
        x: f32,
        y: f32,
    },
    /// An edit completed and was saved; contains a translated status message.
    Edited(String),
}

/// Active annotation tool for the displayed PDF page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PdfTool {
    Select,
    Box,
    Highlight,
    Ink,
    Note,
    Text,
}

#[derive(Clone, Debug)]
struct DrawingState {
    start: (f32, f32),
    current: (f32, f32),
    points: Vec<(f32, f32)>,
}

#[derive(Clone, Debug)]
struct StampDrag {
    id: u32,
    pointer_start: (f32, f32),
    original_pos: (f32, f32),
    current_pos: (f32, f32),
}

fn point_in_stamp_rect(u: f32, v: f32, rect: (f32, f32, f32, f32), padding: f32) -> bool {
    u >= rect.0 - padding && u <= rect.2 + padding && v >= rect.1 - padding && v <= rect.3 + padding
}

fn translate_stamp_rect(rect: (f32, f32, f32, f32), delta: (f32, f32)) -> (f32, f32, f32, f32) {
    (
        rect.0 + delta.0,
        rect.1 + delta.1,
        rect.2 + delta.0,
        rect.3 + delta.1,
    )
}

fn read_page_text_stamps(abs_path: &Path, page: usize) -> Vec<PdfTextStamp> {
    PdfEditSession::open(abs_path)
        .and_then(|session| session.list_text_stamps(page))
        .unwrap_or_default()
}

const BOX_COLOR: (f32, f32, f32) = (0.9, 0.1, 0.1);
const HIGHLIGHT_COLOR: (f32, f32, f32) = (1.0, 0.9, 0.0);
const INK_COLOR: (f32, f32, f32) = (0.1, 0.2, 0.9);
const NOTE_COLOR: (f32, f32, f32) = (1.0, 0.75, 0.0);
const TEXT_COLOR: (f32, f32, f32) = (0.0, 0.0, 0.0);
const TEXT_SIZE: f32 = 14.0;
const INK_WIDTH: f32 = 2.0;
const MIN_DRAW_NORM: f32 = 0.004;
const STAMP_HIT_PADDING: f32 = 0.012;
const STAMP_MOVE_THRESHOLD: f32 = 0.0005;

/// Clamps a 1-based page number into `1..=page_count`. With no pages loaded,
/// returns 1.
pub fn clamp_page(page: usize, page_count: usize) -> usize {
    if page_count == 0 {
        1
    } else {
        page.clamp(1, page_count)
    }
}

pub fn next_page_number(current: usize, page_count: usize) -> usize {
    if page_count == 0 {
        1
    } else {
        clamp_page(current, page_count)
            .saturating_add(1)
            .min(page_count)
    }
}

pub fn previous_page_number(current: usize, page_count: usize) -> usize {
    if page_count == 0 {
        1
    } else {
        clamp_page(current, page_count).saturating_sub(1).max(1)
    }
}

pub fn zoom_in_dpi(dpi: u32) -> u32 {
    clamp_dpi(dpi.saturating_add(ZOOM_STEP))
}

pub fn zoom_out_dpi(dpi: u32) -> u32 {
    clamp_dpi(dpi.saturating_sub(ZOOM_STEP))
}

pub fn dpi_label(language: Language, dpi: u32) -> String {
    let dpi = clamp_dpi(dpi).to_string();
    tr_args(language, TextKey::PdfDpiLabel, &[&dpi])
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum PdfFailure {
    ToolMissing(String),
    Other(String),
}

impl PdfFailure {
    fn from_core(error: &CoreError) -> Self {
        match error {
            CoreError::PdfToolMissing(tool) => Self::ToolMissing(tool.clone()),
            _ => Self::Other(error.to_string()),
        }
    }

    fn format(&self, language: Language) -> String {
        match self {
            Self::ToolMissing(tool) => tr_args(language, TextKey::PdfPreviewRequires, &[tool]),
            Self::Other(message) => tr_args(language, TextKey::PdfCouldNotLoad, &[message]),
        }
    }
}

/// Formats a PDF error for the preview pane, giving a clear install hint when
/// a poppler tool is missing.
pub fn format_pdf_error(language: Language, error: &CoreError) -> String {
    PdfFailure::from_core(error).format(language)
}

fn format_pdf_edit_error(language: Language, error: &CoreError) -> String {
    match error {
        CoreError::PdfToolMissing(tool) if tool == "pdfunite" => {
            tr_args(language, TextKey::PdfMergeToolMissing, &[tool])
        }
        CoreError::PdfToolMissing(tool) => tr_args(language, TextKey::PdfPreviewRequires, &[tool]),
        _ => tr_args(language, TextKey::PdfEditFailed, &[&error.to_string()]),
    }
}

fn normalized_pointer(bounds: Bounds<Pixels>, position: Point<Pixels>) -> Option<(f32, f32)> {
    let width = bounds.size.width.as_f32();
    let height = bounds.size.height.as_f32();
    if width <= 0.0 || height <= 0.0 {
        return None;
    }
    let x = (position.x - bounds.left()).as_f32() / width;
    let y = (position.y - bounds.top()).as_f32() / height;
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    Some((x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)))
}

impl EventEmitter<PdfViewEvent> for PdfView {}

pub struct PdfView {
    active_path: Option<PathBuf>,
    workspace_root: PathBuf,
    /// When true the PDF is an absolute external preview (for example an
    /// Office document rendered to a cached PDF): no editing/stamps and no
    /// workspace-relative writes.
    read_only: bool,
    page: usize,
    page_count: usize,
    dpi: u32,
    rendered_path: Option<PathBuf>,
    loading: bool,
    failure: Option<PdfFailure>,
    theme: Theme,
    language: Language,
    tool: PdfTool,
    drawing: Option<DrawingState>,
    text_stamps: Vec<PdfTextStamp>,
    selected_stamp: Option<u32>,
    stamp_drag: Option<StampDrag>,
    generation: u64,
    renderer: PdfRenderer,
}

impl PdfView {
    pub fn new(theme: Theme, language: Language, _cx: &mut Context<Self>) -> Self {
        Self {
            active_path: None,
            workspace_root: PathBuf::new(),
            read_only: false,
            page: 1,
            page_count: 0,
            dpi: DEFAULT_DPI,
            rendered_path: None,
            loading: false,
            failure: None,
            theme,
            language,
            tool: PdfTool::Select,
            drawing: None,
            text_stamps: Vec::new(),
            selected_stamp: None,
            stamp_drag: None,
            generation: 0,
            renderer: PdfRenderer::with_default_cache(),
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    /// Returns whether the view is showing a read-only rendered preview (no
    /// page edits, annotations, stamps, or edit events).
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    pub fn set_language(&mut self, language: Language, cx: &mut Context<Self>) {
        self.language = language;
        if !self.read_only
            && let Some(failure) = &self.failure
        {
            cx.emit(PdfViewEvent::Error(failure.format(language)));
        }
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.active_path = None;
        self.workspace_root.clear();
        self.read_only = false;
        self.page = 1;
        self.page_count = 0;
        self.dpi = DEFAULT_DPI;
        self.rendered_path = None;
        self.loading = false;
        self.failure = None;
        self.tool = PdfTool::Select;
        self.drawing = None;
        self.text_stamps.clear();
        self.selected_stamp = None;
        self.stamp_drag = None;
        cx.emit(PdfViewEvent::Cleared);
        cx.notify();
    }

    /// Loads a workspace-relative PDF path, resetting navigation/zoom and
    /// asynchronously fetching the page count and rendering page 1.
    pub fn load(&mut self, pdf_path: PathBuf, workspace_root: PathBuf, cx: &mut Context<Self>) {
        self.load_pdf(pdf_path, workspace_root, false, cx);
    }

    /// Loads an absolute PDF path read-only (for example a converted Office
    /// document preview). Page navigation and zoom stay available, while all
    /// editing, annotation, text-stamp, and edit-event paths are disabled.
    pub fn load_absolute_readonly(&mut self, pdf_path: PathBuf, cx: &mut Context<Self>) {
        self.load_pdf(pdf_path, PathBuf::new(), true, cx);
    }

    fn load_pdf(
        &mut self,
        pdf_path: PathBuf,
        workspace_root: PathBuf,
        read_only: bool,
        cx: &mut Context<Self>,
    ) {
        if self.active_path.as_deref() == Some(pdf_path.as_path())
            && self.read_only == read_only
            && (self.loading || (self.page_count > 0 && self.failure.is_none()))
        {
            cx.notify();
            return;
        }

        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.active_path = Some(pdf_path.clone());
        self.workspace_root = workspace_root.clone();
        self.read_only = read_only;
        self.page = 1;
        self.page_count = 0;
        self.dpi = DEFAULT_DPI;
        self.rendered_path = None;
        self.loading = true;
        self.failure = None;
        self.tool = PdfTool::Select;
        self.drawing = None;
        self.text_stamps.clear();
        self.selected_stamp = None;
        self.stamp_drag = None;
        cx.emit(PdfViewEvent::Cleared);

        let abs_path = if read_only {
            pdf_path.clone()
        } else {
            workspace_root.join(&pdf_path)
        };
        let renderer = self.renderer.clone();
        let dpi = self.dpi;
        let request_path = pdf_path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let pages = page_count(&abs_path)?;
                    let rendered = renderer.render_page(&abs_path, 1, dpi)?;
                    let stamps = if read_only {
                        Vec::new()
                    } else {
                        read_page_text_stamps(&abs_path, 1)
                    };
                    Ok::<_, CoreError>((pages, rendered, stamps))
                })
                .await;
            this.update(cx, move |this, cx| {
                if generation != this.generation {
                    return;
                }
                if this.active_path.as_deref() != Some(request_path.as_path()) {
                    return;
                }
                this.loading = false;
                match result {
                    Ok((pages, rendered, stamps)) => {
                        let page_count = pages.max(1);
                        this.page_count = page_count;
                        this.page = 1;
                        this.rendered_path = Some(rendered);
                        this.failure = None;
                        this.text_stamps = stamps;
                        this.selected_stamp = None;
                        this.stamp_drag = None;
                        cx.emit(PdfViewEvent::Loaded {
                            page: 1,
                            page_count,
                            dpi: this.dpi,
                        });
                    }
                    Err(err) => {
                        let failure = PdfFailure::from_core(&err);
                        let message = format_pdf_error(this.language, &err);
                        this.page_count = 0;
                        this.rendered_path = None;
                        this.failure = Some(failure);
                        this.text_stamps.clear();
                        this.selected_stamp = None;
                        this.stamp_drag = None;
                        cx.emit(PdfViewEvent::Error(message));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Reloads the PDF from disk after an external change, preserving the
    /// current page (clamped to the new page count) and zoom level.
    pub fn reload(&mut self, pdf_path: PathBuf, workspace_root: PathBuf, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.active_path = Some(pdf_path.clone());
        self.workspace_root = workspace_root.clone();
        self.read_only = false;
        self.rendered_path = None;
        self.loading = true;
        self.failure = None;
        self.drawing = None;
        self.stamp_drag = None;
        let desired_page = self.page;
        let dpi = self.dpi;
        let abs_path = workspace_root.join(&pdf_path);
        let renderer = self.renderer.clone();
        let request_path = pdf_path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let pages = page_count(&abs_path)?;
                    let page_count = pages.max(1);
                    let target = clamp_page(desired_page, page_count);
                    let rendered = renderer.render_page(&abs_path, target, dpi)?;
                    let stamps = read_page_text_stamps(&abs_path, target);
                    Ok::<_, CoreError>((page_count, target, rendered, stamps))
                })
                .await;
            this.update(cx, move |this, cx| {
                if generation != this.generation {
                    return;
                }
                if this.active_path.as_deref() != Some(request_path.as_path()) {
                    return;
                }
                this.loading = false;
                match result {
                    Ok((page_count, target, rendered, stamps)) => {
                        this.page_count = page_count;
                        this.page = target;
                        this.rendered_path = Some(rendered);
                        this.failure = None;
                        this.text_stamps = stamps;
                        this.stamp_drag = None;
                        if this
                            .selected_stamp
                            .is_some_and(|id| !this.text_stamps.iter().any(|s| s.id == id))
                        {
                            this.selected_stamp = None;
                        }
                        cx.emit(PdfViewEvent::Loaded {
                            page: target,
                            page_count,
                            dpi: this.dpi,
                        });
                    }
                    Err(err) => {
                        let failure = PdfFailure::from_core(&err);
                        let message = format_pdf_error(this.language, &err);
                        this.page_count = 0;
                        this.rendered_path = None;
                        this.failure = Some(failure);
                        this.text_stamps.clear();
                        this.selected_stamp = None;
                        this.stamp_drag = None;
                        cx.emit(PdfViewEvent::Error(message));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub fn next_page(&mut self, cx: &mut Context<Self>) {
        if self.page_count == 0 {
            return;
        }
        let next = next_page_number(self.page, self.page_count);
        self.set_page(next, cx);
    }

    pub fn prev_page(&mut self, cx: &mut Context<Self>) {
        if self.page_count == 0 {
            return;
        }
        let previous = previous_page_number(self.page, self.page_count);
        self.set_page(previous, cx);
    }

    pub fn set_page(&mut self, page: usize, cx: &mut Context<Self>) {
        if self.page_count == 0 {
            return;
        }
        let target = clamp_page(page, self.page_count);
        if target != self.page || self.failure.is_some() {
            self.page = target;
            self.drawing = None;
            self.selected_stamp = None;
            self.stamp_drag = None;
            self.render_current(cx);
        }
    }

    pub fn zoom_in(&mut self, cx: &mut Context<Self>) {
        if self.page_count == 0 {
            return;
        }
        self.drawing = None;
        let next = zoom_in_dpi(self.dpi);
        if next != self.dpi {
            self.dpi = next;
            self.render_current(cx);
        } else {
            cx.notify();
        }
    }

    pub fn zoom_out(&mut self, cx: &mut Context<Self>) {
        if self.page_count == 0 {
            return;
        }
        self.drawing = None;
        let next = zoom_out_dpi(self.dpi);
        if next != self.dpi {
            self.dpi = next;
            self.render_current(cx);
        } else {
            cx.notify();
        }
    }

    pub fn reset_zoom(&mut self, cx: &mut Context<Self>) {
        self.drawing = None;
        if self.dpi != DEFAULT_DPI {
            self.dpi = DEFAULT_DPI;
            if self.page_count > 0 {
                self.render_current(cx);
            } else {
                cx.notify();
            }
        } else {
            cx.notify();
        }
    }

    fn cancel_drawing_internal(&mut self) {
        self.drawing = None;
    }

    /// Cancels any in-progress drawing/selection and returns to the Select tool.
    pub fn cancel_interaction(&mut self, cx: &mut Context<Self>) {
        let changed = self.drawing.take().is_some()
            || self.tool != PdfTool::Select
            || self.selected_stamp.is_some()
            || self.stamp_drag.is_some();
        self.tool = PdfTool::Select;
        self.selected_stamp = None;
        self.stamp_drag = None;
        if changed {
            cx.notify();
        }
    }

    fn select_tool(&mut self, tool: PdfTool, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        self.tool = tool;
        self.drawing = None;
        if tool != PdfTool::Select {
            self.selected_stamp = None;
            self.stamp_drag = None;
        }
        cx.notify();
    }

    pub fn has_selected_stamp(&self) -> bool {
        self.selected_stamp.is_some()
    }

    fn run_edit<F>(&mut self, edit_page: usize, cx: &mut Context<Self>, edit: F) -> bool
    where
        F: FnOnce(
            &mut PdfEditSession,
            usize,
        ) -> notes_core::Result<(usize, Option<usize>, TextKey)>,
    {
        if self.read_only {
            return false;
        }
        let Some(pdf_path) = self.active_path.clone() else {
            return false;
        };
        let absolute = self.workspace_root.join(&pdf_path);
        let result = (|| -> notes_core::Result<(usize, Option<usize>, TextKey)> {
            let mut session = PdfEditSession::open(&absolute)?;
            let outcome = edit(&mut session, edit_page)?;
            session.save()?;
            Ok(outcome)
        })();
        match result {
            Ok((new_page_count, new_page, status_key)) => {
                self.page_count = new_page_count.max(1);
                self.page = new_page.unwrap_or(self.page).clamp(1, self.page_count);
                self.cancel_drawing_internal();
                self.failure = None;
                self.render_current(cx);
                cx.emit(PdfViewEvent::Edited(
                    tr(self.language, status_key).to_string(),
                ));
                cx.notify();
                true
            }
            Err(error) => {
                cx.emit(PdfViewEvent::Error(format_pdf_edit_error(
                    self.language,
                    &error,
                )));
                cx.notify();
                false
            }
        }
    }

    fn rotate_left(&mut self, cx: &mut Context<Self>) {
        let page = self.page;
        self.run_edit(page, cx, |session, page| {
            session.rotate_page(page, -90)?;
            Ok((session.page_count(), Some(page), TextKey::PdfStatusRotated))
        });
    }

    fn rotate_right(&mut self, cx: &mut Context<Self>) {
        let page = self.page;
        self.run_edit(page, cx, |session, page| {
            session.rotate_page(page, 90)?;
            Ok((session.page_count(), Some(page), TextKey::PdfStatusRotated))
        });
    }

    fn move_page_up(&mut self, cx: &mut Context<Self>) {
        if self.page <= 1 {
            return;
        }
        let page = self.page;
        self.run_edit(page, cx, |session, page| {
            session.move_page(page, page - 1)?;
            Ok((
                session.page_count(),
                Some(page - 1),
                TextKey::PdfStatusMoved,
            ))
        });
    }

    fn move_page_down(&mut self, cx: &mut Context<Self>) {
        if self.page >= self.page_count {
            return;
        }
        let page = self.page;
        self.run_edit(page, cx, |session, page| {
            session.move_page(page, page + 1)?;
            Ok((
                session.page_count(),
                Some(page + 1),
                TextKey::PdfStatusMoved,
            ))
        });
    }

    fn insert_blank_page(&mut self, cx: &mut Context<Self>) {
        let page = self.page;
        self.run_edit(page, cx, |session, page| {
            session.insert_blank_page(page)?;
            Ok((
                session.page_count(),
                Some(page + 1),
                TextKey::PdfStatusInserted,
            ))
        });
    }

    pub fn delete_page_at(&mut self, path: &Path, page: usize, cx: &mut Context<Self>) -> bool {
        if self.active_path.as_deref() != Some(path) {
            return false;
        }
        self.run_edit(page, cx, |session, page| {
            session.delete_page(page)?;
            Ok((session.page_count(), None, TextKey::PdfStatusDeleted))
        })
    }

    pub fn merge_pdf(&mut self, other: &Path, cx: &mut Context<Self>) -> bool {
        let page = self.page;
        self.run_edit(page, cx, |session, _page| {
            session.merge_pdf(other)?;
            Ok((session.page_count(), None, TextKey::PdfStatusMerged))
        })
    }

    fn add_rect_current(
        &mut self,
        kind: RectKind,
        rect: (f32, f32, f32, f32),
        cx: &mut Context<Self>,
    ) -> bool {
        let page = self.page;
        let color = match kind {
            RectKind::Box => BOX_COLOR,
            RectKind::Highlight => HIGHLIGHT_COLOR,
        };
        self.run_edit(page, cx, move |session, page| {
            session.add_rect(page, rect, kind, color)?;
            Ok((
                session.page_count(),
                None,
                TextKey::PdfStatusAnnotationAdded,
            ))
        })
    }

    fn add_ink_current(&mut self, points: &[(f32, f32)], cx: &mut Context<Self>) -> bool {
        let page = self.page;
        let strokes = vec![points.to_vec()];
        self.run_edit(page, cx, move |session, page| {
            session.add_ink(page, &strokes, INK_COLOR, INK_WIDTH)?;
            Ok((
                session.page_count(),
                None,
                TextKey::PdfStatusAnnotationAdded,
            ))
        })
    }

    pub fn add_note_at(
        &mut self,
        path: &Path,
        page: usize,
        x: f32,
        y: f32,
        text: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.active_path.as_deref() != Some(path) {
            return false;
        }
        let text = text.to_string();
        self.run_edit(page, cx, move |session, page| {
            session.add_note(page, (x, y), &text, NOTE_COLOR)?;
            Ok((session.page_count(), None, TextKey::PdfStatusNoteAdded))
        })
    }

    pub fn add_text_at(
        &mut self,
        path: &Path,
        page: usize,
        x: f32,
        y: f32,
        text: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.active_path.as_deref() != Some(path) {
            return false;
        }
        let text = text.to_string();
        self.run_edit(page, cx, move |session, page| {
            session.add_text(page, (x, y), &text, TEXT_SIZE, TEXT_COLOR)?;
            Ok((session.page_count(), None, TextKey::PdfStatusTextAdded))
        })
    }

    fn move_stamp(&mut self, id: u32, new_pos: (f32, f32), cx: &mut Context<Self>) {
        let page = self.page;
        let moved = self.run_edit(page, cx, move |session, page| {
            session.move_text_stamp(page, id, new_pos)?;
            Ok((session.page_count(), None, TextKey::PdfStatusTextMoved))
        });
        if moved {
            self.selected_stamp = Some(id);
            self.stamp_drag = None;
            cx.notify();
        }
    }

    /// Deletes the currently selected text stamp, if any.
    pub fn delete_selected_stamp(&mut self, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let Some(id) = self.selected_stamp else {
            return;
        };
        let page = self.page;
        let deleted = self.run_edit(page, cx, move |session, page| {
            session.delete_text_stamp(page, id)?;
            Ok((session.page_count(), None, TextKey::PdfStatusTextRemoved))
        });
        if deleted {
            self.selected_stamp = None;
            self.stamp_drag = None;
            cx.notify();
        }
    }

    fn on_delete_text_click(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_selected_stamp(cx);
    }

    fn on_page_mouse_down(
        &mut self,
        bounds: Bounds<Pixels>,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let Some((u, v)) = normalized_pointer(bounds, position) else {
            return;
        };
        match self.tool {
            PdfTool::Select => {
                let hit = self
                    .text_stamps
                    .iter()
                    .rev()
                    .find(|stamp| point_in_stamp_rect(u, v, stamp.rect_norm, STAMP_HIT_PADDING))
                    .cloned();
                if let Some(stamp) = hit {
                    self.selected_stamp = Some(stamp.id);
                    self.stamp_drag = Some(StampDrag {
                        id: stamp.id,
                        pointer_start: (u, v),
                        original_pos: stamp.pos_norm,
                        current_pos: stamp.pos_norm,
                    });
                } else {
                    self.selected_stamp = None;
                    self.stamp_drag = None;
                }
                cx.notify();
            }
            PdfTool::Note => {
                let Some(path) = self.active_path.clone() else {
                    return;
                };
                self.tool = PdfTool::Select;
                self.drawing = None;
                cx.emit(PdfViewEvent::RequestNote {
                    path,
                    page: self.page,
                    x: u,
                    y: v,
                });
                cx.notify();
            }
            PdfTool::Text => {
                let Some(path) = self.active_path.clone() else {
                    return;
                };
                self.tool = PdfTool::Select;
                self.drawing = None;
                cx.emit(PdfViewEvent::RequestText {
                    path,
                    page: self.page,
                    x: u,
                    y: v,
                });
                cx.notify();
            }
            PdfTool::Box | PdfTool::Highlight | PdfTool::Ink => {
                let points = if self.tool == PdfTool::Ink {
                    vec![(u, v)]
                } else {
                    Vec::new()
                };
                self.drawing = Some(DrawingState {
                    start: (u, v),
                    current: (u, v),
                    points,
                });
                cx.notify();
            }
        }
    }

    fn on_page_mouse_move(
        &mut self,
        bounds: Bounds<Pixels>,
        position: Point<Pixels>,
        dragging: bool,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        if let Some(drag) = self.stamp_drag.as_mut() {
            if !dragging {
                return;
            }
            let Some((u, v)) = normalized_pointer(bounds, position) else {
                return;
            };
            drag.current_pos = (
                (drag.original_pos.0 + (u - drag.pointer_start.0)).clamp(0.0, 1.0),
                (drag.original_pos.1 + (v - drag.pointer_start.1)).clamp(0.0, 1.0),
            );
            cx.notify();
            return;
        }
        if self.drawing.is_none() {
            return;
        }
        if !dragging {
            self.drawing = None;
            cx.notify();
            return;
        }
        let Some((u, v)) = normalized_pointer(bounds, position) else {
            return;
        };
        let Some(drawing) = self.drawing.as_mut() else {
            return;
        };
        drawing.current = (u, v);
        if self.tool == PdfTool::Ink {
            let should_push = drawing.points.last().is_none_or(|(last_u, last_v)| {
                let dx = u - *last_u;
                let dy = v - *last_v;
                dx * dx + dy * dy > 0.000004
            });
            if should_push {
                drawing.points.push((u, v));
            }
        }
        cx.notify();
    }

    fn on_page_mouse_up(
        &mut self,
        bounds: Bounds<Pixels>,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        if let Some(drag) = self.stamp_drag.take() {
            let final_pos = match normalized_pointer(bounds, position) {
                Some((u, v)) => (
                    (drag.original_pos.0 + (u - drag.pointer_start.0)).clamp(0.0, 1.0),
                    (drag.original_pos.1 + (v - drag.pointer_start.1)).clamp(0.0, 1.0),
                ),
                None => drag.current_pos,
            };
            let moved = (final_pos.0 - drag.original_pos.0).abs() > STAMP_MOVE_THRESHOLD
                || (final_pos.1 - drag.original_pos.1).abs() > STAMP_MOVE_THRESHOLD;
            self.selected_stamp = Some(drag.id);
            if moved {
                self.move_stamp(drag.id, final_pos, cx);
            } else {
                cx.notify();
            }
            return;
        }
        let tool = self.tool;
        let Some(mut drawing) = self.drawing.take() else {
            return;
        };
        if let Some((u, v)) = normalized_pointer(bounds, position) {
            drawing.current = (u, v);
            if tool == PdfTool::Ink {
                let should_push = drawing.points.last().is_none_or(|(last_u, last_v)| {
                    let dx = u - *last_u;
                    let dy = v - *last_v;
                    dx * dx + dy * dy > 0.000004
                });
                if should_push {
                    drawing.points.push((u, v));
                }
            }
        }
        self.tool = PdfTool::Select;
        match tool {
            PdfTool::Box | PdfTool::Highlight => {
                let x0 = drawing.start.0.min(drawing.current.0);
                let y0 = drawing.start.1.min(drawing.current.1);
                let x1 = drawing.start.0.max(drawing.current.0);
                let y1 = drawing.start.1.max(drawing.current.1);
                if x1 - x0 >= MIN_DRAW_NORM && y1 - y0 >= MIN_DRAW_NORM {
                    let kind = if tool == PdfTool::Box {
                        RectKind::Box
                    } else {
                        RectKind::Highlight
                    };
                    self.add_rect_current(kind, (x0, y0, x1, y1), cx);
                }
            }
            PdfTool::Ink if drawing.points.len() >= 2 => {
                self.add_ink_current(&drawing.points, cx);
            }
            _ => {}
        }
        cx.notify();
    }

    fn on_rotate_left_click(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.rotate_left(cx);
    }

    fn on_rotate_right_click(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.rotate_right(cx);
    }

    fn on_move_up_click(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.move_page_up(cx);
    }

    fn on_move_down_click(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.move_page_down(cx);
    }

    fn on_insert_blank_click(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.insert_blank_page(cx);
    }

    fn on_delete_page_click(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.active_path.clone() else {
            return;
        };
        cx.emit(PdfViewEvent::RequestDeletePage {
            path,
            page: self.page,
        });
        cx.notify();
    }

    fn on_merge_click(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = self.active_path.clone() else {
            return;
        };
        cx.emit(PdfViewEvent::RequestMerge { path });
        cx.notify();
    }

    fn on_tool_select_click(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.select_tool(PdfTool::Select, cx);
    }

    fn on_tool_box_click(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.select_tool(PdfTool::Box, cx);
    }

    fn on_tool_highlight_click(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.select_tool(PdfTool::Highlight, cx);
    }

    fn on_tool_ink_click(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.select_tool(PdfTool::Ink, cx);
    }

    fn on_tool_note_click(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.select_tool(PdfTool::Note, cx);
    }

    fn on_tool_text_click(&mut self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.select_tool(PdfTool::Text, cx);
    }

    /// Short page/zoom summary for the status bar while a PDF is active.
    pub fn status_label(&self) -> Option<String> {
        if self.active_path.is_some() && self.page_count > 0 {
            let page = self.page.to_string();
            let count = self.page_count.to_string();
            let dpi = dpi_label(self.language, self.dpi);
            Some(tr_args(
                self.language,
                TextKey::PdfStatusPage,
                &[&page, &count, &dpi],
            ))
        } else {
            None
        }
    }

    fn render_current(&mut self, cx: &mut Context<Self>) {
        let Some(pdf_path) = self.active_path.clone() else {
            return;
        };
        if self.page_count == 0 {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let read_only = self.read_only;
        let abs_path = if read_only {
            pdf_path.clone()
        } else {
            self.workspace_root.join(&pdf_path)
        };
        let renderer = self.renderer.clone();
        let page = self.page;
        let dpi = self.dpi;
        self.loading = true;
        self.failure = None;

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let rendered = renderer.render_page(&abs_path, page, dpi);
                    let stamps = if read_only {
                        Vec::new()
                    } else {
                        read_page_text_stamps(&abs_path, page)
                    };
                    (rendered, stamps)
                })
                .await;
            this.update(cx, move |this, cx| {
                if generation != this.generation {
                    return;
                }
                if this.active_path.as_deref() != Some(pdf_path.as_path()) {
                    return;
                }
                this.loading = false;
                let (rendered_result, stamps) = result;
                this.text_stamps = stamps;
                if this
                    .selected_stamp
                    .is_some_and(|id| !this.text_stamps.iter().any(|s| s.id == id))
                {
                    this.selected_stamp = None;
                }
                match rendered_result {
                    Ok(rendered) => {
                        this.rendered_path = Some(rendered);
                        this.failure = None;
                        cx.emit(PdfViewEvent::Loaded {
                            page: this.page,
                            page_count: this.page_count,
                            dpi: this.dpi,
                        });
                    }
                    Err(err) => {
                        let failure = PdfFailure::from_core(&err);
                        let message = format_pdf_error(this.language, &err);
                        this.rendered_path = None;
                        this.failure = Some(failure);
                        cx.emit(PdfViewEvent::Error(message));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn on_prev_click(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.prev_page(cx);
    }

    fn on_next_click(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.next_page(cx);
    }

    fn on_zoom_in_click(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.zoom_in(cx);
    }

    fn on_zoom_out_click(&mut self, _: &ClickEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.zoom_out(cx);
    }

    fn on_zoom_reset_click(
        &mut self,
        _: &ClickEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reset_zoom(cx);
    }

    fn render_toolbar(&self, theme: Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let has_pdf = self.active_path.is_some() && self.page_count > 0;
        let can_prev = has_pdf && self.page > 1;
        let can_next = has_pdf && self.page < self.page_count;
        let can_zoom_out = has_pdf && self.dpi > MIN_DPI;
        let can_zoom_in = has_pdf && self.dpi < MAX_DPI;
        let can_edit = edit_controls_available(has_pdf, self.loading, self.read_only);
        let can_move_up = can_edit && self.page > 1;
        let can_move_down = can_edit && self.page < self.page_count;
        let can_delete = can_edit && self.page_count > 1;
        let can_draw = has_pdf && self.rendered_path.is_some() && !self.read_only;
        let page_label = if self.page_count == 0 {
            tr(self.language, TextKey::PdfPageEmpty).to_string()
        } else {
            let page = self.page.to_string();
            let count = self.page_count.to_string();
            tr_args(self.language, TextKey::PdfPageLabel, &[&page, &count])
        };
        let separator = || {
            div()
                .w(px(1.0))
                .h(px(16.0))
                .bg(theme.border)
                .flex_shrink_0()
        };

        let toolbar = div()
            .id("pdf-toolbar")
            .w_full()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_3()
            .py_2()
            .bg(theme.sidebar_bg)
            .border_b_1()
            .border_color(theme.border)
            .text_xs()
            .overflow_x_scroll()
            .child(pdf_button(
                "pdf-prev",
                tr(self.language, TextKey::PdfPrev).to_string(),
                can_prev,
                theme,
                cx.listener(Self::on_prev_click),
            ))
            .child(pdf_button(
                "pdf-next",
                tr(self.language, TextKey::PdfNext).to_string(),
                can_next,
                theme,
                cx.listener(Self::on_next_click),
            ))
            .child(div().px_1().text_color(theme.text).child(page_label))
            .child(separator())
            .child(pdf_button(
                "pdf-zoom-out",
                "-".to_string(),
                can_zoom_out,
                theme,
                cx.listener(Self::on_zoom_out_click),
            ))
            .child(pdf_button(
                "pdf-zoom-reset",
                dpi_label(self.language, self.dpi),
                has_pdf,
                theme,
                cx.listener(Self::on_zoom_reset_click),
            ))
            .child(pdf_button(
                "pdf-zoom-in",
                "+".to_string(),
                can_zoom_in,
                theme,
                cx.listener(Self::on_zoom_in_click),
            ));
        if self.read_only {
            return toolbar;
        }
        toolbar
            .child(separator())
            .child(pdf_edit_button(
                "pdf-rotate-left",
                tr(self.language, TextKey::PdfRotateLeft).to_string(),
                can_edit,
                false,
                false,
                theme,
                cx.listener(Self::on_rotate_left_click),
            ))
            .child(pdf_edit_button(
                "pdf-rotate-right",
                tr(self.language, TextKey::PdfRotateRight).to_string(),
                can_edit,
                false,
                false,
                theme,
                cx.listener(Self::on_rotate_right_click),
            ))
            .child(pdf_edit_button(
                "pdf-move-up",
                tr(self.language, TextKey::PdfMoveUp).to_string(),
                can_move_up,
                false,
                false,
                theme,
                cx.listener(Self::on_move_up_click),
            ))
            .child(pdf_edit_button(
                "pdf-move-down",
                tr(self.language, TextKey::PdfMoveDown).to_string(),
                can_move_down,
                false,
                false,
                theme,
                cx.listener(Self::on_move_down_click),
            ))
            .child(pdf_edit_button(
                "pdf-insert-blank",
                tr(self.language, TextKey::PdfInsertBlank).to_string(),
                can_edit,
                false,
                false,
                theme,
                cx.listener(Self::on_insert_blank_click),
            ))
            .child(pdf_edit_button(
                "pdf-delete-page",
                tr(self.language, TextKey::PdfDeletePage).to_string(),
                can_delete,
                false,
                true,
                theme,
                cx.listener(Self::on_delete_page_click),
            ))
            .child(pdf_edit_button(
                "pdf-merge",
                tr(self.language, TextKey::PdfMerge).to_string(),
                can_edit,
                false,
                false,
                theme,
                cx.listener(Self::on_merge_click),
            ))
            .child(separator())
            .child(pdf_edit_button(
                "pdf-tool-select",
                tr(self.language, TextKey::PdfToolSelect).to_string(),
                has_pdf,
                self.tool == PdfTool::Select,
                false,
                theme,
                cx.listener(Self::on_tool_select_click),
            ))
            .child(pdf_edit_button(
                "pdf-tool-box",
                tr(self.language, TextKey::PdfToolBox).to_string(),
                can_draw,
                self.tool == PdfTool::Box,
                false,
                theme,
                cx.listener(Self::on_tool_box_click),
            ))
            .child(pdf_edit_button(
                "pdf-tool-highlight",
                tr(self.language, TextKey::PdfToolHighlight).to_string(),
                can_draw,
                self.tool == PdfTool::Highlight,
                false,
                theme,
                cx.listener(Self::on_tool_highlight_click),
            ))
            .child(pdf_edit_button(
                "pdf-tool-ink",
                tr(self.language, TextKey::PdfToolInk).to_string(),
                can_draw,
                self.tool == PdfTool::Ink,
                false,
                theme,
                cx.listener(Self::on_tool_ink_click),
            ))
            .child(pdf_edit_button(
                "pdf-tool-note",
                tr(self.language, TextKey::PdfToolNote).to_string(),
                can_draw,
                self.tool == PdfTool::Note,
                false,
                theme,
                cx.listener(Self::on_tool_note_click),
            ))
            .child(pdf_edit_button(
                "pdf-tool-text",
                tr(self.language, TextKey::PdfToolText).to_string(),
                can_draw,
                self.tool == PdfTool::Text,
                false,
                theme,
                cx.listener(Self::on_tool_text_click),
            ))
            .child(separator())
            .child(pdf_edit_button(
                "pdf-delete-text",
                tr(self.language, TextKey::PdfDeleteText).to_string(),
                can_edit && self.selected_stamp.is_some(),
                false,
                true,
                theme,
                cx.listener(Self::on_delete_text_click),
            ))
    }
}

/// Editing/navigation buttons are only active for a loaded, editable PDF.
fn edit_controls_available(has_pdf: bool, loading: bool, read_only: bool) -> bool {
    has_pdf && !loading && !read_only
}

fn pdf_button(
    id: &'static str,
    label: String,
    enabled: bool,
    theme: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let button = div()
        .id(id)
        .flex_shrink_0()
        .px_2()
        .py_1()
        .rounded_sm()
        .text_xs()
        .bg(if enabled {
            theme.hover_bg
        } else {
            theme.sidebar_bg
        })
        .text_color(if enabled {
            theme.text
        } else {
            theme.muted_text
        })
        .child(label);
    button.when(enabled, move |element| {
        element
            .cursor_pointer()
            .hover(move |style| style.bg(theme.selection))
            .on_click(on_click)
    })
}

fn pdf_edit_button(
    id: &'static str,
    label: String,
    enabled: bool,
    active: bool,
    danger: bool,
    theme: Theme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let background = if active {
        theme.selection
    } else if enabled {
        theme.hover_bg
    } else {
        theme.sidebar_bg
    };
    let text_color = if !enabled {
        theme.muted_text
    } else if danger {
        theme.danger
    } else {
        theme.text
    };
    let hover_bg = theme.selection;
    let button = div()
        .id(id)
        .flex_shrink_0()
        .px_2()
        .py_1()
        .rounded_sm()
        .text_xs()
        .bg(background)
        .text_color(text_color)
        .child(label);
    button.when(enabled, move |element| {
        element
            .cursor_pointer()
            .hover(move |style| style.bg(hover_bg))
            .on_click(on_click)
    })
}

impl Render for PdfView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let language = self.language;
        let entity = cx.entity();
        let toolbar = self.render_toolbar(theme, cx);
        let is_message = self.failure.is_some() || self.loading || self.rendered_path.is_none();

        let body: AnyElement = if let Some(failure) = &self.failure {
            let error = failure.format(language);
            div()
                .max_w(px(520.0))
                .p_4()
                .rounded_md()
                .border_1()
                .border_color(theme.danger)
                .bg(theme.hover_bg)
                .flex()
                .flex_col()
                .gap_2()
                .text_sm()
                .text_color(theme.danger)
                .child(tr(language, TextKey::PdfCouldNotDisplay))
                .child(div().text_color(theme.text).child(error))
                .into_any_element()
        } else if self.loading {
            let message = if self.page_count > 0 {
                let page = self.page.to_string();
                let count = self.page_count.to_string();
                tr_args(language, TextKey::PdfLoadingPage, &[&page, &count])
            } else {
                tr(language, TextKey::PdfLoading).to_string()
            };
            div()
                .p_8()
                .text_sm()
                .text_color(theme.muted_text)
                .child(message)
                .into_any_element()
        } else if self.active_path.is_none() {
            div()
                .p_8()
                .text_sm()
                .text_color(theme.muted_text)
                .child(tr(language, TextKey::PdfNoPdfOpen))
                .into_any_element()
        } else if let Some(path) = &self.rendered_path {
            let path = path.clone();
            let entity_for_canvas = entity.clone();
            let image = img(path).max_w_full().rounded_sm().with_fallback(move || {
                div()
                    .p_4()
                    .text_sm()
                    .text_color(theme.danger)
                    .child(tr(language, TextKey::PdfCouldNotDisplayRendered))
                    .into_any_element()
            });
            let overlay = canvas(
                |_, _, _| (),
                move |bounds, _, window, cx| {
                    let (drawing, tool, stamps, selected, drag) = {
                        let view = entity_for_canvas.read(cx);
                        (
                            view.drawing.clone(),
                            view.tool,
                            view.text_stamps.clone(),
                            view.selected_stamp,
                            view.stamp_drag.clone(),
                        )
                    };
                    let width = bounds.size.width.as_f32();
                    let height = bounds.size.height.as_f32();
                    if tool == PdfTool::Select && width > 0.0 && height > 0.0 {
                        for stamp in &stamps {
                            let mut rect = stamp.rect_norm;
                            if let Some(drag) = drag.as_ref().filter(|drag| drag.id == stamp.id) {
                                rect = translate_stamp_rect(
                                    rect,
                                    (
                                        drag.current_pos.0 - drag.original_pos.0,
                                        drag.current_pos.1 - drag.original_pos.1,
                                    ),
                                );
                            }
                            let x0 = rect.0.clamp(0.0, 1.0);
                            let y0 = rect.1.clamp(0.0, 1.0);
                            let x1 = rect.2.clamp(0.0, 1.0);
                            let y1 = rect.3.clamp(0.0, 1.0);
                            if x1 <= x0 || y1 <= y0 {
                                continue;
                            }
                            let stamp_bounds = Bounds::new(
                                point(
                                    px(bounds.left().as_f32() + x0 * width),
                                    px(bounds.top().as_f32() + y0 * height),
                                ),
                                size(px((x1 - x0) * width), px((y1 - y0) * height)),
                            );
                            if selected == Some(stamp.id) {
                                window.paint_quad(fill(stamp_bounds, theme.accent.opacity(0.10)));
                                window.paint_quad(outline(
                                    stamp_bounds,
                                    theme.accent,
                                    BorderStyle::default(),
                                ));
                                let handle = 4.0;
                                for (hx, hy) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
                                    let center_x = bounds.left().as_f32() + hx * width;
                                    let center_y = bounds.top().as_f32() + hy * height;
                                    let handle_bounds = Bounds::new(
                                        point(
                                            px(center_x - handle / 2.0),
                                            px(center_y - handle / 2.0),
                                        ),
                                        size(px(handle), px(handle)),
                                    );
                                    window.paint_quad(fill(handle_bounds, theme.accent));
                                }
                            } else {
                                window.paint_quad(outline(
                                    stamp_bounds,
                                    theme.muted_text.opacity(0.55),
                                    BorderStyle::default(),
                                ));
                            }
                        }
                    }
                    if let Some(drawing) = drawing
                        && width > 0.0
                        && height > 0.0
                    {
                        match tool {
                            PdfTool::Box | PdfTool::Highlight => {
                                let x0 = drawing.start.0.min(drawing.current.0);
                                let y0 = drawing.start.1.min(drawing.current.1);
                                let x1 = drawing.start.0.max(drawing.current.0);
                                let y1 = drawing.start.1.max(drawing.current.1);
                                let rect_bounds = Bounds::new(
                                    point(
                                        px(bounds.left().as_f32() + x0 * width),
                                        px(bounds.top().as_f32() + y0 * height),
                                    ),
                                    size(px((x1 - x0) * width), px((y1 - y0) * height)),
                                );
                                window.paint_quad(fill(rect_bounds, theme.accent.opacity(0.25)));
                            }
                            PdfTool::Ink if drawing.points.len() >= 2 => {
                                let mut builder = PathBuilder::stroke(px(2.0));
                                for (index, (u, v)) in drawing.points.iter().enumerate() {
                                    let target = point(
                                        px(bounds.left().as_f32() + u * width),
                                        px(bounds.top().as_f32() + v * height),
                                    );
                                    if index == 0 {
                                        builder.move_to(target);
                                    } else {
                                        builder.line_to(target);
                                    }
                                }
                                if let Ok(path) = builder.build() {
                                    window.paint_path(path, theme.accent);
                                }
                            }
                            _ => {}
                        }
                    }
                    let entity_down = entity_for_canvas.clone();
                    window.on_mouse_event(move |ev: &MouseDownEvent, phase, _, cx| {
                        if phase != DispatchPhase::Capture
                            || ev.button != MouseButton::Left
                            || !bounds.contains(&ev.position)
                        {
                            return;
                        }
                        entity_down.update(cx, |this, cx| {
                            this.on_page_mouse_down(bounds, ev.position, cx);
                        });
                    });
                    let entity_move = entity_for_canvas.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        entity_move.update(cx, |this, cx| {
                            this.on_page_mouse_move(bounds, ev.position, ev.dragging(), cx);
                        });
                    });
                    let entity_up = entity_for_canvas.clone();
                    window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                        if phase != DispatchPhase::Capture || ev.button != MouseButton::Left {
                            return;
                        }
                        entity_up.update(cx, |this, cx| {
                            this.on_page_mouse_up(bounds, ev.position, cx);
                        });
                    });
                },
            )
            .absolute()
            .top(px(0.0))
            .left(px(0.0))
            .size_full();
            div()
                .relative()
                .when(self.tool != PdfTool::Select && !self.read_only, |element| {
                    element.cursor(CursorStyle::Crosshair)
                })
                .child(image)
                .when(!self.read_only, |element| element.child(overlay))
                .into_any_element()
        } else {
            div()
                .p_8()
                .text_sm()
                .text_color(theme.muted_text)
                .child(tr(language, TextKey::PdfNoPageRendered))
                .into_any_element()
        };

        let content: AnyElement = if is_message {
            div()
                .id("pdf-scroll")
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .flex()
                .items_center()
                .justify_center()
                .p(px(16.0))
                .bg(theme.editor_bg)
                .child(body)
                .into_any_element()
        } else {
            div()
                .id("pdf-scroll")
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .overflow_scroll()
                .bg(theme.editor_bg)
                .child(
                    div()
                        .w_full()
                        .flex()
                        .justify_center()
                        .p(px(16.0))
                        .child(body),
                )
                .into_any_element()
        };

        div()
            .id("pdf-view")
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.editor_bg)
            .child(toolbar)
            .child(content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_only_mode_hides_edit_controls() {
        assert!(edit_controls_available(true, false, false));
        assert!(!edit_controls_available(true, false, true));
        assert!(!edit_controls_available(true, true, false));
        assert!(!edit_controls_available(false, false, false));
    }

    #[test]
    fn stamp_hit_testing_uses_padded_rect() {
        let rect = (0.2, 0.3, 0.5, 0.4);
        assert!(point_in_stamp_rect(0.2, 0.3, rect, 0.01));
        assert!(point_in_stamp_rect(0.51, 0.41, rect, 0.012));
        assert!(!point_in_stamp_rect(0.55, 0.45, rect, 0.012));
    }

    #[test]
    fn stamp_rect_translation_moves_all_edges() {
        let moved = translate_stamp_rect((0.1, 0.2, 0.3, 0.4), (0.05, -0.05));
        let expected = (0.15, 0.15, 0.35, 0.35);
        for (actual, expected) in [moved.0, moved.1, moved.2, moved.3]
            .into_iter()
            .zip([expected.0, expected.1, expected.2, expected.3])
        {
            assert!((actual - expected).abs() < 1e-6, "{moved:?}");
        }
    }

    #[test]
    fn clamp_page_handles_zero_and_out_of_range() {
        assert_eq!(clamp_page(0, 5), 1);
        assert_eq!(clamp_page(1, 5), 1);
        assert_eq!(clamp_page(4, 5), 4);
        assert_eq!(clamp_page(99, 5), 5);
        assert_eq!(clamp_page(5, 0), 1);
    }

    #[test]
    fn page_navigation_clamps_at_bounds() {
        assert_eq!(next_page_number(1, 3), 2);
        assert_eq!(next_page_number(3, 3), 3);
        assert_eq!(next_page_number(1, 0), 1);
        assert_eq!(previous_page_number(3, 3), 2);
        assert_eq!(previous_page_number(1, 3), 1);
        assert_eq!(previous_page_number(1, 0), 1);
    }

    #[test]
    fn zoom_steps_clamp_to_supported_dpi_range() {
        assert_eq!(zoom_in_dpi(DEFAULT_DPI), DEFAULT_DPI + ZOOM_STEP);
        assert_eq!(zoom_in_dpi(MAX_DPI), MAX_DPI);
        assert_eq!(zoom_out_dpi(DEFAULT_DPI), DEFAULT_DPI - ZOOM_STEP);
        assert_eq!(zoom_out_dpi(MIN_DPI), MIN_DPI);
        assert_eq!(zoom_out_dpi(0), MIN_DPI);
        assert_eq!(zoom_in_dpi(u32::MAX), MAX_DPI);
    }

    #[test]
    fn dpi_label_formats_clamped_dpi() {
        assert_eq!(dpi_label(Language::English, DEFAULT_DPI), "150 DPI");
        assert_eq!(dpi_label(Language::English, 1), format!("{MIN_DPI} DPI"));
        assert_eq!(dpi_label(Language::English, 9999), format!("{MAX_DPI} DPI"));
    }

    #[test]
    fn pointer_normalization_clamps_to_displayed_bounds() {
        let bounds = Bounds::new(point(px(10.0), px(20.0)), size(px(100.0), px(200.0)));
        assert_eq!(
            normalized_pointer(bounds, point(px(60.0), px(120.0))),
            Some((0.5, 0.5))
        );
        assert_eq!(
            normalized_pointer(bounds, point(px(-50.0), px(500.0))),
            Some((0.0, 1.0))
        );
        let empty = Bounds::new(point(px(0.0), px(0.0)), size(px(0.0), px(100.0)));
        assert_eq!(normalized_pointer(empty, point(px(0.0), px(0.0))), None);
    }

    #[test]
    fn edit_error_formats_merge_tool_hint() {
        let missing = format_pdf_edit_error(
            Language::English,
            &CoreError::PdfToolMissing("pdfunite".to_string()),
        );
        assert!(missing.contains("pdfunite"));
        assert!(missing.contains("poppler-utils"));
        let other =
            format_pdf_edit_error(Language::Turkish, &CoreError::Parse("bad edit".to_string()));
        assert!(other.contains("PDF düzenlenemedi"));
        assert!(other.contains("bad edit"));
    }

    #[test]
    fn formats_missing_tool_and_other_errors() {
        let missing = format_pdf_error(
            Language::English,
            &CoreError::PdfToolMissing("pdftoppm".to_string()),
        );
        assert!(missing.contains("pdftoppm"));
        assert!(missing.contains("poppler-utils"));
        assert!(missing.contains("Install it"));

        let other = format_pdf_error(Language::English, &CoreError::Parse("bad pdf".to_string()));
        assert!(other.contains("bad pdf"));
        assert!(other.starts_with("Could not load PDF:"));

        let german = format_pdf_error(
            Language::German,
            &CoreError::PdfToolMissing("pdftoppm".to_string()),
        );
        assert!(german.contains("poppler-utils"));
        assert!(german.contains("Installieren"));
    }
}
