//! Shared document preview renderer, image resolution, and preview pipeline helpers.

use std::ffi::OsString;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};

use gpui::prelude::*;
use gpui::{
    AnyElement, Context, Div, EventEmitter, FontStyle, FontWeight, HighlightStyle, InteractiveText,
    IntoElement, ParentElement, Render, SharedString, StrikethroughStyle, Styled, StyledImage,
    StyledText, UnderlineStyle, WeakEntity, Window, div, img, px,
};
use notes_core::{Block, Document, Inline};

use crate::i18n::{Language, TextKey, tr, tr_args};
use crate::theme::Theme;

pub const PARSE_DEBOUNCE_MS: u64 = 150;

/// Events emitted by the preview entity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreviewEvent {
    LinkClicked(String),
}

/// Result of resolving an image source against the active workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageResolution {
    /// A local image path inside the workspace.
    Local(PathBuf),
    /// A remote or otherwise non-local resource that is not loaded in the MVP.
    Remote,
    /// A path that is absolute or escapes the workspace.
    Invalid,
}

fn is_remote_source(src: &str) -> bool {
    let lower = src.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("data:")
        || lower.starts_with("mailto:")
        || lower.starts_with("//")
        || lower.contains("://")
}

fn looks_absolute(src: &str) -> bool {
    if src.starts_with('/') || src.starts_with('\\') {
        return true;
    }
    let bytes = src.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\')
}

/// Resolves a document image `src` relative to the currently open file,
/// rejecting absolute paths and paths that escape the workspace.
pub fn resolve_image_path(file_rel: &Path, src: &str, workspace_root: &Path) -> ImageResolution {
    let trimmed = src.trim();
    if trimmed.is_empty() {
        return ImageResolution::Invalid;
    }
    if is_remote_source(trimmed) {
        return ImageResolution::Remote;
    }
    if looks_absolute(trimmed) {
        return ImageResolution::Invalid;
    }

    let parent = file_rel.parent().unwrap_or_else(|| Path::new(""));
    let mut parts: Vec<OsString> = Vec::new();
    for component in parent.join(trimmed).components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => parts.push(part.to_os_string()),
            Component::ParentDir => {
                if parts.pop().is_none() {
                    return ImageResolution::Invalid;
                }
            }
            Component::RootDir | Component::Prefix(_) => return ImageResolution::Invalid,
        }
    }

    let mut relative = PathBuf::new();
    for part in parts {
        relative.push(part);
    }
    ImageResolution::Local(workspace_root.join(relative))
}

/// Formats the marker for a list item at `index`.
pub fn list_marker(ordered: bool, start: Option<u64>, index: usize) -> String {
    if ordered {
        format!("{}.", start.unwrap_or(1).saturating_add(index as u64))
    } else {
        "•".to_string()
    }
}

/// Whether the content differs from the last content that was requested/parsed.
pub fn content_needs_parse(last_requested: Option<&str>, current: &str) -> bool {
    last_requested != Some(current)
}

/// Whether a background request still matches the current generation.
pub fn is_current_generation(request: u64, current: u64) -> bool {
    request == current
}

pub struct Preview {
    theme: Theme,
    language: Language,
    document: Option<Document>,
    error: Option<String>,
    base_file: PathBuf,
    workspace_root: PathBuf,
}

impl EventEmitter<PreviewEvent> for Preview {}

impl Preview {
    pub fn new(theme: Theme, language: Language, _cx: &mut Context<Self>) -> Self {
        Self {
            theme,
            language,
            document: None,
            error: None,
            base_file: PathBuf::new(),
            workspace_root: PathBuf::new(),
        }
    }

    pub fn set_document(
        &mut self,
        document: Document,
        base_file: PathBuf,
        workspace_root: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.document = Some(document);
        self.error = None;
        self.base_file = base_file;
        self.workspace_root = workspace_root;
        cx.notify();
    }

    pub fn set_error(
        &mut self,
        message: impl Into<String>,
        base_file: PathBuf,
        workspace_root: PathBuf,
        cx: &mut Context<Self>,
    ) {
        self.document = None;
        self.error = Some(message.into());
        self.base_file = base_file;
        self.workspace_root = workspace_root;
        cx.notify();
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    pub fn set_language(&mut self, language: Language, cx: &mut Context<Self>) {
        self.language = language;
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.document = None;
        self.error = None;
        self.base_file = PathBuf::new();
        self.workspace_root = PathBuf::new();
        cx.notify();
    }
}

#[derive(Clone, Default)]
struct InlineStyle {
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    link: Option<String>,
}

#[derive(Default)]
struct TextSegment {
    text: String,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    links: Vec<(Range<usize>, String)>,
    code_ranges: Vec<Range<usize>>,
}

enum InlineSegment {
    Text(TextSegment),
    Image { alt: String, src: String },
}

const TABLE_MIN_COLUMN_WEIGHT: f32 = 6.0;
const TABLE_MAX_COLUMN_WEIGHT: f32 = 48.0;
const TABLE_MAX_CELL_CHARS: usize = 80;

#[derive(Debug, Clone, PartialEq)]
struct TableLayout {
    columns: usize,
    weights: Vec<f32>,
}

#[derive(Debug, Clone, PartialEq)]
struct TableRowCellLayout {
    /// Index into the row's cells; `None` is an empty padding cell.
    cell: Option<usize>,
    span: usize,
    weight: f32,
}

fn inline_char_count(inlines: &[Inline], remaining: &mut usize) -> usize {
    let mut count = 0;
    for inline in inlines {
        if *remaining == 0 {
            break;
        }
        match inline {
            Inline::Text(text) | Inline::Code(text) => {
                let chars = text.chars().count().min(*remaining);
                *remaining -= chars;
                count += chars;
            }
            Inline::Bold(children)
            | Inline::Italic(children)
            | Inline::Strikethrough(children)
            | Inline::Link { text: children, .. } => {
                count += inline_char_count(children, remaining);
            }
            Inline::Image { alt, .. } => {
                let chars = alt.chars().count().min(*remaining);
                *remaining -= chars;
                count += chars;
            }
            Inline::LineBreak => {
                *remaining -= 1;
                count += 1;
            }
        }
    }
    count
}

fn cell_char_count(cell: &[Inline]) -> usize {
    let mut remaining = TABLE_MAX_CELL_CHARS;
    inline_char_count(cell, &mut remaining)
}

fn cell_span(spans: &[u16], index: usize) -> usize {
    spans
        .get(index)
        .copied()
        .map(|span| usize::from(span.max(1)))
        .unwrap_or(1)
}

fn row_span_total(spans: &[u16], cells: usize) -> usize {
    (0..cells).map(|index| cell_span(spans, index)).sum()
}

fn table_column_count(
    headers: &[Vec<Inline>],
    rows: &[Vec<Vec<Inline>>],
    header_spans: &[u16],
    row_spans: &[Vec<u16>],
) -> usize {
    let header_columns = row_span_total(header_spans, headers.len());
    rows.iter()
        .enumerate()
        .map(|(row_index, row)| {
            let spans = row_spans.get(row_index).map(Vec::as_slice).unwrap_or(&[]);
            row_span_total(spans, row.len())
        })
        .max()
        .unwrap_or(0)
        .max(header_columns)
}

fn table_column_layout(
    headers: &[Vec<Inline>],
    rows: &[Vec<Vec<Inline>>],
    header_spans: &[u16],
    row_spans: &[Vec<u16>],
) -> TableLayout {
    let columns = table_column_count(headers, rows, header_spans, row_spans);
    if columns == 0 {
        return TableLayout {
            columns,
            weights: Vec::new(),
        };
    }
    let mut content = vec![0usize; columns];
    let mut apply_row = |cells: &[Vec<Inline>], spans: &[u16]| {
        let mut column = 0usize;
        for (index, cell) in cells.iter().enumerate() {
            if column >= columns {
                break;
            }
            let span = cell_span(spans, index).min(columns - column);
            let contribution = cell_char_count(cell).div_ceil(span);
            for slot in &mut content[column..column + span] {
                *slot = (*slot).max(contribution);
            }
            column += span;
        }
    };
    apply_row(headers, header_spans);
    for (row_index, row) in rows.iter().enumerate() {
        let spans = row_spans.get(row_index).map(Vec::as_slice).unwrap_or(&[]);
        apply_row(row, spans);
    }
    let weights = content
        .into_iter()
        .map(|chars| (chars as f32).clamp(TABLE_MIN_COLUMN_WEIGHT, TABLE_MAX_COLUMN_WEIGHT))
        .collect();
    TableLayout { columns, weights }
}

fn table_row_layout(
    cell_count: usize,
    spans: &[u16],
    layout: &TableLayout,
) -> Vec<TableRowCellLayout> {
    let mut cells = Vec::new();
    let mut column = 0usize;
    for index in 0..cell_count {
        if column >= layout.columns {
            break;
        }
        let span = cell_span(spans, index).min(layout.columns - column);
        let weight = layout.weights[column..column + span].iter().sum();
        cells.push(TableRowCellLayout {
            cell: Some(index),
            span,
            weight,
        });
        column += span;
    }
    while column < layout.columns {
        let weight = layout.weights[column];
        cells.push(TableRowCellLayout {
            cell: None,
            span: 1,
            weight,
        });
        column += 1;
    }
    cells
}

struct PreviewRenderer<'a> {
    theme: Theme,
    language: Language,
    base_file: &'a Path,
    workspace_root: &'a Path,
    entity: WeakEntity<Preview>,
}

fn heading_style(level: u8) -> (f32, FontWeight) {
    match level {
        1 => (30.0, FontWeight::BOLD),
        2 => (26.0, FontWeight::BOLD),
        3 => (22.0, FontWeight::SEMIBOLD),
        4 => (19.0, FontWeight::SEMIBOLD),
        5 => (17.0, FontWeight::SEMIBOLD),
        _ => (15.0, FontWeight::SEMIBOLD),
    }
}

fn fallback_image_box(language: Language, alt: &str, src: &str, theme: Theme) -> AnyElement {
    let label = if alt.trim().is_empty() {
        tr_args(language, TextKey::PreviewImageFallback, &[src])
    } else {
        tr_args(language, TextKey::PreviewImageAltFallback, &[alt, src])
    };
    div()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .rounded_sm()
        .border_1()
        .border_color(theme.border)
        .bg(theme.hover_bg)
        .text_xs()
        .text_color(theme.muted_text)
        .child(label)
        .into_any_element()
}

impl PreviewRenderer<'_> {
    fn render_blocks(&self, blocks: &[Block], prefix: &str) -> Div {
        let mut container = div().w_full().flex().flex_col().gap_3();
        for (index, block) in blocks.iter().enumerate() {
            container = container.child(self.render_block(block, &format!("{prefix}-{index}")));
        }
        container
    }

    fn render_block(&self, block: &Block, id: &str) -> AnyElement {
        let theme = self.theme;
        match block {
            Block::Heading { level, inlines } => {
                let (size, weight) = heading_style(*level);
                div()
                    .w_full()
                    .text_size(px(size))
                    .line_height(px(size * 1.3))
                    .font_weight(weight)
                    .text_color(theme.heading)
                    .child(self.render_inlines(inlines, &format!("{id}-h")))
                    .into_any_element()
            }
            Block::Paragraph(inlines) => self.render_inlines(inlines, &format!("{id}-p")),
            Block::CodeBlock { lang, code } => {
                let mut block = div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .bg(theme.code_bg)
                    .border_1()
                    .border_color(theme.border)
                    .rounded_sm()
                    .overflow_hidden();
                if let Some(lang) = lang
                    && !lang.trim().is_empty()
                {
                    block = block.child(
                        div()
                            .px_3()
                            .py_1()
                            .border_b_1()
                            .border_color(theme.border)
                            .font_family(".ZedMono")
                            .text_xs()
                            .text_color(theme.muted_text)
                            .child(lang.clone()),
                    );
                }
                let code_id = format!("preview-code-{id}");
                block = block.child(
                    div().id(code_id).w_full().overflow_x_scroll().child(
                        div()
                            .p_3()
                            .w_full()
                            .font_family(".ZedMono")
                            .text_size(px(13.0))
                            .line_height(px(20.0))
                            .text_color(theme.code)
                            .whitespace_nowrap()
                            .child(code.clone()),
                    ),
                );
                block.into_any_element()
            }
            Block::List {
                ordered,
                start,
                items,
            } => {
                let mut list = div().w_full().flex().flex_col().gap_1();
                for (index, item) in items.iter().enumerate() {
                    let marker = list_marker(*ordered, *start, index);
                    let item_id = format!("{id}-item-{index}");
                    let body = self.render_blocks(item, &item_id);
                    list = list.child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .items_start()
                            .gap_2()
                            .child(
                                div()
                                    .w(px(24.0))
                                    .flex_shrink_0()
                                    .text_color(theme.muted_text)
                                    .child(marker),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .text_color(theme.text)
                                    .child(body),
                            ),
                    );
                }
                list.into_any_element()
            }
            Block::BlockQuote(blocks) => div()
                .w_full()
                .pl_3()
                .border_l_3()
                .border_color(theme.quote_border)
                .child(self.render_blocks(blocks, &format!("{id}-quote")))
                .into_any_element(),
            Block::Table {
                headers,
                rows,
                header_spans,
                row_spans,
            } => self.render_table(headers, rows, header_spans, row_spans, id),
            Block::Image { alt, src } => self.render_image(alt, src, false),
            Block::ThematicBreak => div()
                .w_full()
                .h(px(1.0))
                .bg(theme.border)
                .into_any_element(),
        }
    }

    fn render_table(
        &self,
        headers: &[Vec<Inline>],
        rows: &[Vec<Vec<Inline>>],
        header_spans: &[u16],
        row_spans: &[Vec<u16>],
        id: &str,
    ) -> AnyElement {
        let theme = self.theme;
        let layout = table_column_layout(headers, rows, header_spans, row_spans);
        if layout.columns == 0 {
            return div().into_any_element();
        }

        let mut table = div()
            .w_full()
            .min_w(px(layout.columns as f32 * 120.0))
            .flex()
            .flex_col()
            .border_1()
            .border_color(theme.border)
            .rounded_sm()
            .overflow_hidden();

        let render_row =
            |cells: &[Vec<Inline>], spans: &[u16], header: bool, row_id: &str| -> Div {
                let mut row = div().w_full().flex().flex_row().bg(if header {
                    theme.table_header_bg
                } else {
                    theme.editor_bg
                });
                for (position, cell_layout) in table_row_layout(cells.len(), spans, &layout)
                    .into_iter()
                    .enumerate()
                {
                    debug_assert!(cell_layout.span >= 1);
                    let mut cell_div = div()
                        .flex_basis(px(0.0))
                        .flex_grow(cell_layout.weight)
                        .min_w(px(0.0))
                        .px_3()
                        .py_2()
                        .border_r_1()
                        .border_b_1()
                        .border_color(theme.border)
                        .text_sm();
                    if header {
                        cell_div = cell_div
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.heading);
                    } else {
                        cell_div = cell_div.text_color(theme.text);
                    }
                    if let Some(index) = cell_layout.cell
                        && let Some(inlines) = cells.get(index)
                    {
                        cell_div = cell_div
                            .child(self.render_inlines(inlines, &format!("{row_id}-c{position}")));
                    }
                    row = row.child(cell_div);
                }
                row
            };

        if !headers.is_empty() {
            table = table.child(render_row(
                headers,
                header_spans,
                true,
                &format!("{id}-head"),
            ));
        }
        for (row_index, row) in rows.iter().enumerate() {
            let spans = row_spans.get(row_index).map(Vec::as_slice).unwrap_or(&[]);
            table = table.child(render_row(
                row,
                spans,
                false,
                &format!("{id}-row-{row_index}"),
            ));
        }
        div()
            .id(format!("{id}-table-scroll"))
            .w_full()
            .overflow_x_scroll()
            .child(table)
            .into_any_element()
    }

    fn render_inlines(&self, inlines: &[Inline], id: &str) -> AnyElement {
        let mut segments = Vec::new();
        let mut current = TextSegment::default();
        self.collect_inlines(inlines, InlineStyle::default(), &mut segments, &mut current);
        if !current.text.is_empty() {
            segments.push(InlineSegment::Text(current));
        }
        if segments.is_empty() {
            return div().into_any_element();
        }
        if segments.len() == 1
            && let Some(InlineSegment::Text(segment)) = segments.pop()
        {
            return self.render_text_segment(segment, id.to_string());
        }

        let mut container = div().w_full().flex().flex_col().gap_1();
        for (index, segment) in segments.into_iter().enumerate() {
            match segment {
                InlineSegment::Text(segment) => {
                    container = container
                        .child(self.render_text_segment(segment, format!("{id}-s{index}")));
                }
                InlineSegment::Image { alt, src } => {
                    container = container.child(self.render_image(&alt, &src, true));
                }
            }
        }
        container.into_any_element()
    }

    fn collect_inlines(
        &self,
        inlines: &[Inline],
        style: InlineStyle,
        segments: &mut Vec<InlineSegment>,
        current: &mut TextSegment,
    ) {
        for inline in inlines {
            match inline {
                Inline::Text(text) => self.append_text(current, text, style.clone()),
                Inline::Bold(children) => {
                    let mut nested = style.clone();
                    nested.bold = true;
                    self.collect_inlines(children, nested, segments, current);
                }
                Inline::Italic(children) => {
                    let mut nested = style.clone();
                    nested.italic = true;
                    self.collect_inlines(children, nested, segments, current);
                }
                Inline::Strikethrough(children) => {
                    let mut nested = style.clone();
                    nested.strike = true;
                    self.collect_inlines(children, nested, segments, current);
                }
                Inline::Code(text) => {
                    let mut nested = style.clone();
                    nested.code = true;
                    self.append_text(current, text, nested);
                }
                Inline::Link { text, url } => {
                    let mut nested = style.clone();
                    nested.link = Some(url.clone());
                    self.collect_inlines(text, nested, segments, current);
                }
                Inline::Image { alt, src } => {
                    if !current.text.is_empty() {
                        segments.push(InlineSegment::Text(std::mem::take(current)));
                    }
                    segments.push(InlineSegment::Image {
                        alt: alt.clone(),
                        src: src.clone(),
                    });
                }
                Inline::LineBreak => self.append_text(current, "\n", style.clone()),
            }
        }
    }

    fn append_text(&self, current: &mut TextSegment, text: &str, style: InlineStyle) {
        if text.is_empty() {
            return;
        }
        let start = current.text.len();
        current.text.push_str(text);
        let end = current.text.len();
        let range = start..end;
        let theme = self.theme;
        let color = match (&style.link, style.code) {
            (Some(_), _) => Some(theme.accent.into()),
            (None, true) => Some(theme.code.into()),
            _ => None,
        };
        let highlight = HighlightStyle {
            color,
            font_weight: style.bold.then_some(FontWeight::SEMIBOLD),
            font_style: style.italic.then_some(FontStyle::Italic),
            background_color: style.code.then_some(theme.code_bg.into()),
            underline: style.link.as_ref().map(|_| UnderlineStyle {
                thickness: px(1.0),
                color: Some(theme.accent.into()),
                wavy: false,
            }),
            strikethrough: style.strike.then_some(StrikethroughStyle {
                thickness: px(1.0),
                color: Some(theme.muted_text.into()),
            }),
            fade_out: None,
        };
        current.highlights.push((range.clone(), highlight));
        if style.code {
            current.code_ranges.push(range.clone());
        }
        if let Some(url) = &style.link {
            current.links.push((range, url.clone()));
        }
    }

    fn render_text_segment(&self, segment: TextSegment, id: String) -> AnyElement {
        let TextSegment {
            text,
            highlights,
            links,
            code_ranges,
        } = segment;
        if text.is_empty() {
            return div().into_any_element();
        }
        let mut styled = StyledText::new(SharedString::from(text)).with_highlights(highlights);
        if !code_ranges.is_empty() {
            let overrides: Vec<(Range<usize>, SharedString)> = code_ranges
                .into_iter()
                .map(|range| (range, SharedString::from(".ZedMono")))
                .collect();
            styled = styled.with_font_family_overrides(overrides);
        }
        if links.is_empty() {
            return div().w_full().child(styled).into_any_element();
        }

        let ranges: Vec<Range<usize>> = links.iter().map(|(range, _)| range.clone()).collect();
        let urls: Vec<String> = links.into_iter().map(|(_, url)| url).collect();
        let weak = self.entity.clone();
        let interactive =
            InteractiveText::new(SharedString::from(format!("preview-inline-{id}")), styled)
                .on_click(ranges, move |index, _window, cx| {
                    if let Some(url) = urls.get(index).cloned() {
                        weak.update(cx, |_preview, cx| {
                            cx.emit(PreviewEvent::LinkClicked(url));
                        })
                        .ok();
                    }
                });
        div().w_full().child(interactive).into_any_element()
    }

    fn render_image(&self, alt: &str, src: &str, inline: bool) -> AnyElement {
        let language = self.language;
        let max_width = if inline { px(320.0) } else { px(640.0) };
        match resolve_image_path(self.base_file, src, self.workspace_root) {
            ImageResolution::Local(path) if path.is_file() => {
                let alt_owned = alt.to_string();
                let src_owned = src.to_string();
                let theme = self.theme;
                img(path)
                    .max_w(max_width)
                    .rounded_sm()
                    .with_fallback(move || {
                        fallback_image_box(language, &alt_owned, &src_owned, theme)
                    })
                    .into_any_element()
            }
            _ => fallback_image_box(self.language, alt, src, self.theme),
        }
    }
}

impl Render for Preview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let language = self.language;
        let entity = cx.weak_entity();
        let content = if let Some(error) = &self.error {
            div()
                .p_3()
                .rounded_sm()
                .border_1()
                .border_color(theme.danger)
                .bg(theme.hover_bg)
                .text_sm()
                .text_color(theme.danger)
                .child(tr_args(language, TextKey::PreviewError, &[error]))
                .into_any_element()
        } else if let Some(document) = &self.document {
            if document.blocks.is_empty() {
                div()
                    .text_sm()
                    .text_color(theme.muted_text)
                    .child(tr(language, TextKey::NothingToPreview))
                    .into_any_element()
            } else {
                let renderer = PreviewRenderer {
                    theme,
                    language,
                    base_file: &self.base_file,
                    workspace_root: &self.workspace_root,
                    entity,
                };
                renderer
                    .render_blocks(&document.blocks, "root")
                    .into_any_element()
            }
        } else {
            div()
                .text_sm()
                .text_color(theme.muted_text)
                .child(tr(language, TextKey::PreviewPlaceholder))
                .into_any_element()
        };

        div()
            .id("preview")
            .size_full()
            .overflow_y_scroll()
            .bg(theme.editor_bg)
            .child(
                div()
                    .w_full()
                    .p(px(20.0))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .text_color(theme.text)
                    .text_size(px(15.0))
                    .line_height(px(22.0))
                    .child(content),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_relative_image_inside_file_directory() {
        let root = Path::new("workspace");
        assert_eq!(
            resolve_image_path(Path::new("notes/doc.md"), "img/pic.png", root),
            ImageResolution::Local(root.join("notes").join("img").join("pic.png"))
        );
        assert_eq!(
            resolve_image_path(Path::new("doc.md"), "img/pic.png", root),
            ImageResolution::Local(root.join("img").join("pic.png"))
        );
        assert_eq!(
            resolve_image_path(Path::new("notes/doc.md"), "../shared/pic.png", root),
            ImageResolution::Local(root.join("shared").join("pic.png"))
        );
        assert_eq!(
            resolve_image_path(Path::new("notes/doc.md"), "./a/../b.png", root),
            ImageResolution::Local(root.join("notes").join("b.png"))
        );
    }

    #[test]
    fn rejects_escaping_and_absolute_image_paths() {
        let root = Path::new("workspace");
        assert_eq!(
            resolve_image_path(Path::new("notes/doc.md"), "../../outside.png", root),
            ImageResolution::Invalid
        );
        assert_eq!(
            resolve_image_path(Path::new("doc.md"), "../outside.png", root),
            ImageResolution::Invalid
        );
        assert_eq!(
            resolve_image_path(Path::new("notes/doc.md"), "/etc/passwd", root),
            ImageResolution::Invalid
        );
        assert_eq!(
            resolve_image_path(Path::new("notes/doc.md"), "C:\\Windows\\x.png", root),
            ImageResolution::Invalid
        );
        assert_eq!(
            resolve_image_path(Path::new("notes/doc.md"), "   ", root),
            ImageResolution::Invalid
        );
    }

    #[test]
    fn marks_remote_image_sources_as_not_loaded() {
        let root = Path::new("workspace");
        for src in [
            "http://example.com/a.png",
            "https://example.com/a.png",
            "HTTPS://example.com/a.png",
            "data:image/png;base64,AAAA",
            "mailto:someone@example.com",
            "//cdn.example.com/a.png",
            "ftp://example.com/a.png",
        ] {
            assert_eq!(
                resolve_image_path(Path::new("doc.md"), src, root),
                ImageResolution::Remote,
                "src: {src}"
            );
        }
    }

    #[test]
    fn missing_local_image_still_resolves_to_local_path() {
        let root = Path::new("workspace");
        assert_eq!(
            resolve_image_path(Path::new("notes/doc.md"), "missing.png", root),
            ImageResolution::Local(root.join("notes").join("missing.png"))
        );
    }

    #[test]
    fn list_markers_use_start_and_bullets() {
        assert_eq!(list_marker(false, None, 0), "•");
        assert_eq!(list_marker(false, Some(4), 3), "•");
        assert_eq!(list_marker(true, None, 0), "1.");
        assert_eq!(list_marker(true, None, 2), "3.");
        assert_eq!(list_marker(true, Some(5), 0), "5.");
        assert_eq!(list_marker(true, Some(5), 2), "7.");
    }

    #[test]
    fn content_guard_ignores_unchanged_content() {
        assert!(!content_needs_parse(Some("hello"), "hello"));
        assert!(content_needs_parse(Some("hello"), "hello!"));
        assert!(content_needs_parse(None, "hello"));
    }

    #[test]
    fn generation_guard_rejects_stale_requests() {
        assert!(is_current_generation(7, 7));
        assert!(!is_current_generation(6, 7));
        assert!(!is_current_generation(7, 8));
    }

    fn text_cell(value: &str) -> Vec<Inline> {
        vec![Inline::Text(value.to_string())]
    }

    #[test]
    fn table_column_layout_counts_spans_and_weights_content() {
        let headers: Vec<Vec<Inline>> = Vec::new();
        let rows = vec![
            vec![text_cell("Section title spanning all columns")],
            vec![text_cell("1"), text_cell(&"x".repeat(100)), text_cell("3")],
        ];
        let header_spans: Vec<u16> = Vec::new();
        let row_spans = vec![vec![4], vec![1, 2, 1]];
        let layout = table_column_layout(&headers, &rows, &header_spans, &row_spans);
        assert_eq!(layout.columns, 4);
        assert_eq!(layout.weights.len(), 4);
        assert_eq!(layout.weights[0], 9.0);
        assert_eq!(layout.weights[1], 40.0);
        assert_eq!(layout.weights[2], 40.0);
        assert_eq!(layout.weights[3], 9.0);
    }

    #[test]
    fn table_column_layout_caps_long_single_column_cells() {
        let layout = table_column_layout(&[text_cell(&"x".repeat(200))], &[], &[], &[]);
        assert_eq!(layout.columns, 1);
        assert_eq!(layout.weights, vec![TABLE_MAX_COLUMN_WEIGHT]);
    }

    #[test]
    fn table_column_layout_uses_min_weight_for_empty_and_ragged_columns() {
        let headers = vec![text_cell("A"), text_cell(""), text_cell("C")];
        let rows = vec![vec![text_cell("1")]];
        let layout = table_column_layout(&headers, &rows, &[], &[]);
        assert_eq!(layout.columns, 3);
        assert_eq!(layout.weights, vec![6.0, 6.0, 6.0]);
        let empty = table_column_layout(&[], &[], &[], &[]);
        assert_eq!(empty.columns, 0);
        assert!(empty.weights.is_empty());
    }

    #[test]
    fn table_column_layout_handles_missing_and_zero_spans() {
        let headers = vec![text_cell("H")];
        let rows = vec![vec![text_cell("a")]];
        let layout = table_column_layout(&headers, &rows, &[0], &[vec![3]]);
        assert_eq!(layout.columns, 3);
        let row_spans = [0u16];
        let row = table_row_layout(2, &row_spans, &layout);
        assert_eq!(row.len(), 3);
        assert_eq!(row[0].cell, Some(0));
        assert_eq!(row[0].span, 1);
        assert_eq!(row[1].cell, Some(1));
        assert_eq!(row[1].span, 1);
        assert_eq!(row[2].cell, None);
    }

    #[test]
    fn table_row_layout_spans_padding_and_overflow() {
        let layout = TableLayout {
            columns: 4,
            weights: vec![6.0, 12.0, 18.0, 24.0],
        };
        let row = table_row_layout(1, &[2], &layout);
        assert_eq!(
            row,
            vec![
                TableRowCellLayout {
                    cell: Some(0),
                    span: 2,
                    weight: 18.0,
                },
                TableRowCellLayout {
                    cell: None,
                    span: 1,
                    weight: 18.0,
                },
                TableRowCellLayout {
                    cell: None,
                    span: 1,
                    weight: 24.0,
                },
            ]
        );

        let overflow_layout = TableLayout {
            columns: 3,
            weights: vec![6.0, 12.0, 18.0],
        };
        let overflow = table_row_layout(3, &[2, 1, 5], &overflow_layout);
        assert_eq!(
            overflow,
            vec![
                TableRowCellLayout {
                    cell: Some(0),
                    span: 2,
                    weight: 18.0,
                },
                TableRowCellLayout {
                    cell: Some(1),
                    span: 1,
                    weight: 18.0,
                },
            ]
        );
        let extra_cells = table_row_layout(5, &[], &overflow_layout);
        assert_eq!(extra_cells.len(), 3);
        assert!(extra_cells.iter().all(|cell| cell.cell.is_some()));
    }

    #[test]
    fn table_cell_char_counts_handle_nested_inlines_and_cap() {
        let nested = vec![
            Inline::Bold(vec![Inline::Text("abcd".to_string())]),
            Inline::Text("ef".to_string()),
            Inline::LineBreak,
        ];
        assert_eq!(cell_char_count(&nested), 7);
        let long = vec![Inline::Text("x".repeat(200))];
        assert_eq!(cell_char_count(&long), TABLE_MAX_CELL_CHARS);
        assert_eq!(
            cell_char_count(&[Inline::Image {
                alt: "alt".to_string(),
                src: "x.png".to_string()
            }]),
            3
        );
    }
}
