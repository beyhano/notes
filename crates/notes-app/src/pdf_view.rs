//! PDF viewer entity: background page count/rasterization, navigation, zoom, and rendering.

use std::path::PathBuf;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, ClickEvent, Context, Div, EventEmitter, IntoElement, Render, Stateful,
    StyledImage, Window, div, img, px,
};
use notes_core::{CoreError, DEFAULT_DPI, MAX_DPI, MIN_DPI, PdfRenderer, clamp_dpi, page_count};

use crate::i18n::{Language, TextKey, tr, tr_args};
use crate::theme::Theme;

pub const ZOOM_STEP: u32 = 25;

/// Events emitted by the PDF viewer so the shell can surface errors and
/// status updates outside the pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PdfViewEvent {
    /// A page rendered successfully.
    Loaded {
        page: usize,
        page_count: usize,
        dpi: u32,
    },
    /// Loading or rendering failed; contains a user-facing message.
    Error(String),
    /// The viewer was cleared or switched to a non-PDF tab.
    Cleared,
}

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

impl EventEmitter<PdfViewEvent> for PdfView {}

pub struct PdfView {
    active_path: Option<PathBuf>,
    workspace_root: PathBuf,
    page: usize,
    page_count: usize,
    dpi: u32,
    rendered_path: Option<PathBuf>,
    loading: bool,
    failure: Option<PdfFailure>,
    theme: Theme,
    language: Language,
    generation: u64,
    renderer: PdfRenderer,
}

impl PdfView {
    pub fn new(theme: Theme, language: Language, _cx: &mut Context<Self>) -> Self {
        Self {
            active_path: None,
            workspace_root: PathBuf::new(),
            page: 1,
            page_count: 0,
            dpi: DEFAULT_DPI,
            rendered_path: None,
            loading: false,
            failure: None,
            theme,
            language,
            generation: 0,
            renderer: PdfRenderer::with_default_cache(),
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    pub fn set_language(&mut self, language: Language, cx: &mut Context<Self>) {
        self.language = language;
        if let Some(failure) = &self.failure {
            cx.emit(PdfViewEvent::Error(failure.format(language)));
        }
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.active_path = None;
        self.workspace_root.clear();
        self.page = 1;
        self.page_count = 0;
        self.dpi = DEFAULT_DPI;
        self.rendered_path = None;
        self.loading = false;
        self.failure = None;
        cx.emit(PdfViewEvent::Cleared);
        cx.notify();
    }

    /// Loads a workspace-relative PDF path, resetting navigation/zoom and
    /// asynchronously fetching the page count and rendering page 1.
    pub fn load(&mut self, pdf_path: PathBuf, workspace_root: PathBuf, cx: &mut Context<Self>) {
        if self.active_path.as_deref() == Some(pdf_path.as_path())
            && (self.loading || (self.page_count > 0 && self.failure.is_none()))
        {
            cx.notify();
            return;
        }

        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        self.active_path = Some(pdf_path.clone());
        self.workspace_root = workspace_root.clone();
        self.page = 1;
        self.page_count = 0;
        self.dpi = DEFAULT_DPI;
        self.rendered_path = None;
        self.loading = true;
        self.failure = None;
        cx.emit(PdfViewEvent::Cleared);

        let abs_path = workspace_root.join(&pdf_path);
        let renderer = self.renderer.clone();
        let dpi = self.dpi;
        let request_path = pdf_path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let pages = page_count(&abs_path)?;
                    let rendered = renderer.render_page(&abs_path, 1, dpi)?;
                    Ok::<_, CoreError>((pages, rendered))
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
                    Ok((pages, rendered)) => {
                        let page_count = pages.max(1);
                        this.page_count = page_count;
                        this.page = 1;
                        this.rendered_path = Some(rendered);
                        this.failure = None;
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
            self.render_current(cx);
        }
    }

    pub fn zoom_in(&mut self, cx: &mut Context<Self>) {
        if self.page_count == 0 {
            return;
        }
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
        let next = zoom_out_dpi(self.dpi);
        if next != self.dpi {
            self.dpi = next;
            self.render_current(cx);
        } else {
            cx.notify();
        }
    }

    pub fn reset_zoom(&mut self, cx: &mut Context<Self>) {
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
        let abs_path = self.workspace_root.join(&pdf_path);
        let renderer = self.renderer.clone();
        let page = self.page;
        let dpi = self.dpi;
        self.loading = true;
        self.failure = None;

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { renderer.render_page(&abs_path, page, dpi) })
                .await;
            this.update(cx, move |this, cx| {
                if generation != this.generation {
                    return;
                }
                if this.active_path.as_deref() != Some(pdf_path.as_path()) {
                    return;
                }
                this.loading = false;
                match result {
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

    fn render_toolbar(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let has_pdf = self.active_path.is_some() && self.page_count > 0;
        let can_prev = has_pdf && self.page > 1;
        let can_next = has_pdf && self.page < self.page_count;
        let can_zoom_out = has_pdf && self.dpi > MIN_DPI;
        let can_zoom_in = has_pdf && self.dpi < MAX_DPI;
        let page_label = if self.page_count == 0 {
            tr(self.language, TextKey::PdfPageEmpty).to_string()
        } else {
            let page = self.page.to_string();
            let count = self.page_count.to_string();
            tr_args(self.language, TextKey::PdfPageLabel, &[&page, &count])
        };

        div()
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
            .child(div().flex_1())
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
            ))
    }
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

impl Render for PdfView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let language = self.language;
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
            img(path)
                .max_w_full()
                .rounded_sm()
                .with_fallback(move || {
                    div()
                        .p_4()
                        .text_sm()
                        .text_color(theme.danger)
                        .child(tr(language, TextKey::PdfCouldNotDisplayRendered))
                        .into_any_element()
                })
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
