//! Custom multiline text editor and single-line prompt input entities.

use std::ops::Range;

use gpui::prelude::*;
use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, Element, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, FocusHandle, Focusable, Font, GlobalElementId, Hsla,
    InspectorElementId, IntoElement, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PaintQuad, Pixels, Point, Render, ScrollHandle, ShapedLine, SharedString, Style,
    TextAlign, TextRun, UTF16Selection, Window, actions, div, fill, point, px, relative, size,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::format::{FormatAction, apply_format as apply_markdown_format};
use crate::theme::Theme;

actions!(
    editor,
    [
        FormatBold,
        FormatItalic,
        FormatLink,
        Backspace,
        Delete,
        Left,
        Right,
        Up,
        Down,
        Home,
        End,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectAll,
        Paste,
        Copy,
        Cut,
        Enter,
        Tab,
        Undo,
        Redo,
    ]
);

const EDITOR_FONT_SIZE: f32 = 14.0;
const EDITOR_LINE_HEIGHT: f32 = 20.0;
const PROMPT_FONT_SIZE: f32 = 14.0;
const PROMPT_LINE_HEIGHT: f32 = 20.0;
pub const UNDO_LIMIT: usize = 200;

/// Which syntax highlighting rules apply to editor content.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorSyntax {
    Markdown,
    Plain,
}

/// Event emitted by an editor for content/selection changes and context menus.
#[derive(Clone, Debug, PartialEq)]
pub enum EditorEvent {
    Changed,
    ContextMenu(Point<Pixels>),
}

pub type Snapshot = (String, Range<usize>);

// ---------------------------------------------------------------------------
// Pure text helpers
// ---------------------------------------------------------------------------

fn clamp_to_char_boundary(content: &str, offset: usize) -> usize {
    let mut offset = offset.min(content.len());
    while offset > 0 && !content.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

pub fn offset_from_utf16(content: &str, offset: usize) -> usize {
    let mut utf8_offset = 0;
    let mut utf16_count = 0;
    for ch in content.chars() {
        if utf16_count >= offset {
            break;
        }
        utf16_count += ch.len_utf16();
        utf8_offset += ch.len_utf8();
    }
    utf8_offset
}

pub fn offset_to_utf16(content: &str, offset: usize) -> usize {
    let mut utf16_offset = 0;
    let mut utf8_count = 0;
    for ch in content.chars() {
        if utf8_count >= offset {
            break;
        }
        utf8_count += ch.len_utf8();
        utf16_offset += ch.len_utf16();
    }
    utf16_offset
}

pub fn range_from_utf16(content: &str, range: &Range<usize>) -> Range<usize> {
    offset_from_utf16(content, range.start)..offset_from_utf16(content, range.end)
}

pub fn range_to_utf16(content: &str, range: &Range<usize>) -> Range<usize> {
    offset_to_utf16(content, range.start)..offset_to_utf16(content, range.end)
}

pub fn clamp_range(content: &str, range: &Range<usize>) -> Range<usize> {
    let a = clamp_to_char_boundary(content, range.start.min(content.len()));
    let b = clamp_to_char_boundary(content, range.end.min(content.len()));
    if a <= b { a..b } else { b..a }
}

fn previous_boundary(content: &str, offset: usize) -> usize {
    let offset = clamp_to_char_boundary(content, offset);
    content
        .grapheme_indices(true)
        .rev()
        .find_map(|(idx, _)| (idx < offset).then_some(idx))
        .unwrap_or(0)
}

fn next_boundary(content: &str, offset: usize) -> usize {
    let offset = clamp_to_char_boundary(content, offset);
    content
        .grapheme_indices(true)
        .find_map(|(idx, _)| (idx > offset).then_some(idx))
        .unwrap_or(content.len())
}

pub fn line_start_offset(content: &str, offset: usize) -> usize {
    let offset = clamp_to_char_boundary(content, offset);
    content[..offset].rfind('\n').map_or(0, |idx| idx + 1)
}

pub fn line_end_offset(content: &str, offset: usize) -> usize {
    let offset = clamp_to_char_boundary(content, offset);
    content[offset..]
        .find('\n')
        .map_or(content.len(), |idx| offset + idx)
}

pub fn line_count(content: &str) -> usize {
    content.bytes().filter(|byte| *byte == b'\n').count() + 1
}

/// Returns the 1-based line and 1-based column for a byte offset.
pub fn line_col(content: &str, offset: usize) -> (usize, usize) {
    let offset = clamp_to_char_boundary(content, offset);
    let before = &content[..offset];
    let line = before.bytes().filter(|byte| *byte == b'\n').count() + 1;
    let line_start = before.rfind('\n').map_or(0, |idx| idx + 1);
    let col = content[line_start..offset].chars().count() + 1;
    (line, col)
}

/// Converts a 1-based line and 1-based column into a byte offset.
pub fn offset_from_line_col(content: &str, line: usize, col: usize) -> usize {
    let target_line = line.max(1) - 1;
    let mut current_line = 0;
    let mut line_start = 0;
    for (idx, ch) in content.char_indices() {
        if current_line == target_line {
            break;
        }
        if ch == '\n' {
            current_line += 1;
            line_start = idx + 1;
        }
    }
    if current_line < target_line {
        return content.len();
    }
    let line_end = content[line_start..]
        .find('\n')
        .map_or(content.len(), |idx| line_start + idx);
    let line_text = &content[line_start..line_end];
    let target_col = col.max(1) - 1;
    let byte_in_line = line_text
        .char_indices()
        .nth(target_col)
        .map_or(line_text.len(), |(idx, _)| idx);
    line_start + byte_in_line
}

/// Returns the byte offset at the start of a 1-based line, clamped to the
/// document's line range.
pub fn offset_for_line(content: &str, line: usize) -> usize {
    let line = line.clamp(1, line_count(content));
    offset_from_line_col(content, line, 1)
}

pub fn offset_for_vertical_move(
    content: &str,
    offset: usize,
    delta: isize,
    preferred_col: usize,
) -> usize {
    let (line, col) = line_col(content, offset);
    let current = line as isize - 1;
    let last = line_count(content) as isize - 1;
    let target = (current + delta).clamp(0, last);
    let col = if preferred_col == 0 {
        col
    } else {
        preferred_col
    };
    offset_from_line_col(content, target as usize + 1, col)
}

pub fn apply_insert(content: &str, range: Range<usize>, inserted: &str) -> (String, Range<usize>) {
    let range = clamp_range(content, &range);
    let mut new_content =
        String::with_capacity(content.len() - (range.end - range.start) + inserted.len());
    new_content.push_str(&content[..range.start]);
    new_content.push_str(inserted);
    new_content.push_str(&content[range.end..]);
    let cursor = range.start + inserted.len();
    (new_content, cursor..cursor)
}

pub fn apply_delete(content: &str, range: Range<usize>) -> (String, Range<usize>) {
    apply_insert(content, range, "")
}

/// Returns the byte ranges of each line, excluding line breaks.
pub fn line_ranges(content: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = 0;
    for (idx, ch) in content.char_indices() {
        if ch == '\n' {
            ranges.push(start..idx);
            start = idx + 1;
        }
    }
    ranges.push(start..content.len());
    ranges
}

pub fn push_undo(undo: &mut Vec<Snapshot>, content: &str, range: Range<usize>) {
    if undo.len() >= UNDO_LIMIT {
        let excess = undo.len() + 1 - UNDO_LIMIT;
        undo.drain(..excess);
    }
    undo.push((content.to_string(), range));
}

pub fn undo_transition(
    undo: &mut Vec<Snapshot>,
    redo: &mut Vec<Snapshot>,
    current_content: &str,
    current_range: Range<usize>,
) -> Option<Snapshot> {
    let snapshot = undo.pop()?;
    push_undo(redo, current_content, current_range);
    Some(snapshot)
}

pub fn redo_transition(
    undo: &mut Vec<Snapshot>,
    redo: &mut Vec<Snapshot>,
    current_content: &str,
    current_range: Range<usize>,
) -> Option<Snapshot> {
    let snapshot = redo.pop()?;
    push_undo(undo, current_content, current_range);
    Some(snapshot)
}

// ---------------------------------------------------------------------------
// Markdown syntax runs
// ---------------------------------------------------------------------------

fn push_run(runs: &mut Vec<TextRun>, len: usize, font: &Font, color: Hsla) {
    if len == 0 {
        return;
    }
    if let Some(last) = runs.last_mut()
        && last.color == color
        && last.font == *font
        && last.background_color.is_none()
        && last.underline.is_none()
        && last.strikethrough.is_none()
    {
        last.len += len;
        return;
    }
    runs.push(TextRun {
        len,
        font: font.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    });
}

fn plain_line_runs(line: &str, base_font: &Font, theme: &Theme) -> Vec<TextRun> {
    let mut runs = Vec::new();
    push_run(&mut runs, line.len(), base_font, theme.text.into());
    runs
}

fn markdown_line_runs(
    line: &str,
    base_font: &Font,
    theme: &Theme,
    in_code_fence: &mut bool,
) -> Vec<TextRun> {
    let base_color: Hsla = theme.text.into();
    let heading_color: Hsla = theme.heading.into();
    let code_color: Hsla = theme.code.into();
    let link_color: Hsla = theme.accent.into();

    let trimmed = line.trim_start();
    let is_fence = trimmed.starts_with("```") || trimmed.starts_with("~~~");
    if *in_code_fence || is_fence {
        if is_fence {
            *in_code_fence = !*in_code_fence;
        }
        let mut runs = Vec::new();
        push_run(&mut runs, line.len(), base_font, code_color);
        return runs;
    }

    if trimmed.starts_with('#') {
        let mut runs = Vec::new();
        push_run(
            &mut runs,
            line.len(),
            &base_font.clone().bold(),
            heading_color,
        );
        return runs;
    }

    let mut runs = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < line.len() {
        if bytes[i] == b'`' {
            if let Some(rel_end) = line[i + 1..].find('`') {
                let end = i + 1 + rel_end + 1;
                push_run(&mut runs, end - i, base_font, code_color);
                i = end;
                continue;
            }
            push_run(&mut runs, 1, base_font, base_color);
            i += 1;
            continue;
        }
        if line[i..].starts_with("**") {
            if let Some(rel_end) = line[i + 2..].find("**") {
                let end = i + 2 + rel_end + 2;
                push_run(&mut runs, end - i, &base_font.clone().bold(), base_color);
                i = end;
                continue;
            }
            push_run(&mut runs, 2, base_font, base_color);
            i += 2;
            continue;
        }
        if bytes[i] == b'[' {
            if let Some(close) = line[i + 1..].find("](") {
                let label_end = i + 1 + close;
                if let Some(url_close) = line[label_end + 2..].find(')') {
                    let end = label_end + 2 + url_close + 1;
                    push_run(&mut runs, end - i, base_font, link_color);
                    i = end;
                    continue;
                }
            }
            push_run(&mut runs, 1, base_font, base_color);
            i += 1;
            continue;
        }
        if bytes[i] == b'*' || bytes[i] == b'_' {
            let marker = bytes[i];
            if let Some(rel_end) = line[i + 1..].find(marker as char) {
                let end = i + 1 + rel_end + 1;
                push_run(&mut runs, end - i, &base_font.clone().italic(), base_color);
                i = end;
                continue;
            }
            push_run(&mut runs, 1, base_font, base_color);
            i += 1;
            continue;
        }

        let start = i;
        i += 1;
        while i < line.len() {
            let byte = bytes[i];
            if byte == b'`' || byte == b'*' || byte == b'_' || byte == b'[' {
                break;
            }
            i += 1;
        }
        push_run(&mut runs, i - start, base_font, base_color);
    }
    runs
}

// ---------------------------------------------------------------------------
// Editor entity
// ---------------------------------------------------------------------------

struct EditorLayout {
    lines: Vec<ShapedLine>,
    line_ranges: Vec<Range<usize>>,
    line_height: Pixels,
}

struct EditorShape {
    lines: Vec<ShapedLine>,
    line_ranges: Vec<Range<usize>>,
    line_height: Pixels,
}

pub struct Editor {
    content: String,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    focus_handle: FocusHandle,
    last_layout: Option<EditorLayout>,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
    selection_anchor: Option<usize>,
    preferred_col: Option<usize>,
    undo_stack: Vec<Snapshot>,
    redo_stack: Vec<Snapshot>,
    theme: Theme,
    syntax: EditorSyntax,
    scroll_handle: ScrollHandle,
    read_only: bool,
}

impl gpui::EventEmitter<EditorEvent> for Editor {}

impl Focusable for Editor {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn shape_editor_content(
    content: &str,
    syntax: EditorSyntax,
    theme: Theme,
    window: &mut Window,
) -> EditorShape {
    let base_font = window.text_style().font();
    let font_size = px(EDITOR_FONT_SIZE);
    let line_height = px(EDITOR_LINE_HEIGHT);
    let ranges = line_ranges(content);
    let mut in_code_fence = false;
    let mut lines = Vec::with_capacity(ranges.len());
    for range in &ranges {
        let line_text = &content[range.clone()];
        let runs = match syntax {
            EditorSyntax::Markdown => {
                markdown_line_runs(line_text, &base_font, &theme, &mut in_code_fence)
            }
            EditorSyntax::Plain => plain_line_runs(line_text, &base_font, &theme),
        };
        let shaped = window.text_system().shape_line(
            SharedString::from(line_text.to_string()),
            font_size,
            &runs,
            None,
        );
        lines.push(shaped);
    }
    EditorShape {
        lines,
        line_ranges: ranges,
        line_height,
    }
}

impl Editor {
    pub fn new(
        content: impl Into<String>,
        syntax: EditorSyntax,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let content = content.into();
        Self {
            content,
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            focus_handle: cx.focus_handle(),
            last_layout: None,
            last_bounds: None,
            is_selecting: false,
            selection_anchor: None,
            preferred_col: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            theme,
            syntax,
            scroll_handle: ScrollHandle::new(),
            read_only: false,
        }
    }

    /// Creates a read-only editor for viewing large text files.
    pub fn new_read_only(
        content: impl Into<String>,
        syntax: EditorSyntax,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut editor = Self::new(content, syntax, theme, cx);
        editor.read_only = true;
        editor
    }

    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    pub fn content(&self) -> &str {
        &self.content
    }

    pub fn cursor_position(&self) -> (usize, usize) {
        line_col(&self.content, self.cursor_offset())
    }

    /// Moves the cursor to the start of a 1-based line and clears any selection.
    pub fn goto_line(&mut self, line: usize, window: &mut Window, cx: &mut Context<Self>) {
        let offset = offset_for_line(&self.content, line);
        self.marked_range = None;
        self.apply_selection(None, offset, None, window, cx);
    }

    /// Applies a Markdown formatting action to the current selection.
    ///
    /// No-ops for read-only or non-Markdown editors. Content changes are
    /// recorded on the undo stack and emit `EditorEvent::Changed`.
    pub fn apply_format(
        &mut self,
        action: FormatAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only || self.syntax != EditorSyntax::Markdown {
            return;
        }
        let range = clamp_range(&self.content, &self.selected_range);
        let (new_content, new_selection) = apply_markdown_format(&self.content, range, action);
        let changed = new_content != self.content;
        if changed {
            push_undo(
                &mut self.undo_stack,
                &self.content,
                self.selected_range.clone(),
            );
            self.redo_stack.clear();
            self.content = new_content;
        }
        let new_selection = clamp_range(&self.content, &new_selection);
        self.selected_range = new_selection;
        self.selection_reversed = false;
        self.selection_anchor = None;
        self.preferred_col = None;
        self.marked_range = None;
        if changed {
            self.after_edit(window, cx);
        } else {
            self.after_selection_change(window, cx);
        }
    }

    /// Cuts the current selection to the clipboard when editable.
    pub fn cut_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if !self.selected_range.is_empty() {
            let range = clamp_range(&self.content, &self.selected_range);
            if !range.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(
                    self.content[range.clone()].to_string(),
                ));
                self.replace_range(range, "", true, window, cx);
            }
        }
    }

    /// Copies the current selection to the clipboard.
    pub fn copy_selection(&mut self, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            let range = clamp_range(&self.content, &self.selected_range);
            if !range.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(self.content[range].to_string()));
            }
        }
    }

    /// Pastes clipboard text over the current selection when editable.
    pub fn paste_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.replace_selection_with(&text, window, cx);
        }
    }

    /// Selects the entire document.
    pub fn select_all_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let len = self.content.len();
        self.apply_selection(Some(0), len, None, window, cx);
    }

    fn format_bold(&mut self, _: &FormatBold, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_format(FormatAction::Bold, window, cx);
    }

    fn format_italic(&mut self, _: &FormatItalic, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_format(FormatAction::Italic, window, cx);
    }

    fn format_link(&mut self, _: &FormatLink, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_format(FormatAction::Link, window, cx);
    }

    #[allow(dead_code)]
    pub fn set_content(
        &mut self,
        text: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.content = text.into();
        self.selected_range = 0..0;
        self.selection_reversed = false;
        self.marked_range = None;
        self.selection_anchor = None;
        self.preferred_col = None;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.is_selecting = false;
        self.last_layout = None;
        self.scroll_handle.set_offset(point(px(0.0), px(0.0)));
        window.notify_text_input_changed(&self.focus_handle);
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn selection_anchor_offset(&self) -> usize {
        self.selection_anchor.unwrap_or({
            if self.selection_reversed {
                self.selected_range.end
            } else {
                self.selected_range.start
            }
        })
    }

    fn emit_changed(&mut self, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::Changed);
        cx.notify();
    }

    fn ensure_cursor_visible(&self) {
        let Some(layout) = &self.last_layout else {
            return;
        };
        let bounds = self.scroll_handle.bounds();
        if bounds.size.height <= px(0.0) || bounds.size.width <= px(0.0) {
            return;
        }
        let offset = self.scroll_handle.offset();
        let max_offset = self.scroll_handle.max_offset();
        let cursor = self.cursor_offset();
        let line = line_col(&self.content, cursor).0.saturating_sub(1);
        let line = line.min(layout.lines.len().saturating_sub(1));
        let y = layout.line_height * line as f32;
        let mut scroll_y = offset.y;
        if y < scroll_y {
            scroll_y = y;
        } else if y + layout.line_height > scroll_y + bounds.size.height {
            scroll_y = y + layout.line_height - bounds.size.height;
        }
        let in_line = cursor.saturating_sub(line_start_offset(&self.content, cursor));
        let x = layout.lines[line].x_for_index(in_line);
        let mut scroll_x = offset.x;
        if x < scroll_x {
            scroll_x = x;
        } else if x + px(8.0) > scroll_x + bounds.size.width {
            scroll_x = x + px(8.0) - bounds.size.width;
        }
        let clamped_x = scroll_x.clamp(-max_offset.x, px(0.0));
        let clamped_y = scroll_y.clamp(-max_offset.y, px(0.0));
        if clamped_x != offset.x || clamped_y != offset.y {
            self.scroll_handle.set_offset(point(clamped_x, clamped_y));
        }
    }

    fn after_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.notify_text_input_changed(&self.focus_handle);
        window.notify_text_selection_changed(&self.focus_handle);
        self.ensure_cursor_visible();
        self.emit_changed(cx);
    }

    fn after_selection_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.notify_text_selection_changed(&self.focus_handle);
        self.ensure_cursor_visible();
        self.emit_changed(cx);
    }

    fn apply_selection(
        &mut self,
        anchor: Option<usize>,
        cursor: usize,
        preferred_col: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let len = self.content.len();
        let cursor = clamp_to_char_boundary(&self.content, cursor.min(len));
        match anchor {
            Some(anchor) => {
                let anchor = clamp_to_char_boundary(&self.content, anchor.min(len));
                self.selected_range = anchor.min(cursor)..anchor.max(cursor);
                self.selection_reversed = cursor < anchor;
                self.selection_anchor = Some(anchor);
            }
            None => {
                self.selected_range = cursor..cursor;
                self.selection_reversed = false;
                self.selection_anchor = None;
            }
        }
        self.preferred_col = preferred_col;
        self.after_selection_change(window, cx);
    }

    fn replace_range(
        &mut self,
        range: Range<usize>,
        text: &str,
        record_undo: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let range = clamp_range(&self.content, &range);
        if range.is_empty() && text.is_empty() {
            return;
        }
        if record_undo {
            push_undo(
                &mut self.undo_stack,
                &self.content,
                self.selected_range.clone(),
            );
            self.redo_stack.clear();
        }
        let (new_content, selection) = if text.is_empty() {
            apply_delete(&self.content, range)
        } else {
            apply_insert(&self.content, range, text)
        };
        self.content = new_content;
        self.selected_range = selection;
        self.selection_reversed = false;
        self.selection_anchor = None;
        self.preferred_col = None;
        self.marked_range = None;
        self.after_edit(window, cx);
    }

    fn replace_selection_with(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let range = clamp_range(&self.content, &self.selected_range);
        self.replace_range(range, text, true, window, cx);
    }

    fn offset_for_window_point(&self, position: Point<Pixels>) -> Option<usize> {
        let layout = self.last_layout.as_ref()?;
        let bounds = self.last_bounds.as_ref()?;
        if layout.lines.is_empty() {
            return None;
        }
        let relative_y = position.y - bounds.top();
        let line = (relative_y / layout.line_height).floor() as isize;
        let line = line.clamp(0, layout.lines.len() as isize - 1) as usize;
        let relative_x = position.x - bounds.left();
        let shaped = &layout.lines[line];
        let line_range = &layout.line_ranges[line];
        let col = shaped.closest_index_for_x(relative_x);
        Some((line_range.start + col).min(line_range.end))
    }

    fn local_point_for_offset(
        &self,
        offset: usize,
        layout: &EditorLayout,
    ) -> (usize, Pixels, Pixels) {
        let line = line_col(&self.content, offset).0.saturating_sub(1);
        let line = line.min(layout.lines.len().saturating_sub(1));
        let range = &layout.line_ranges[line];
        let in_line = offset
            .saturating_sub(range.start)
            .min(range.end.saturating_sub(range.start));
        let x = layout.lines[line].x_for_index(in_line);
        let y = layout.line_height * line as f32;
        (line, x, y)
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let offset = previous_boundary(&self.content, self.cursor_offset());
            self.apply_selection(None, offset, None, window, cx);
        } else {
            let start = clamp_range(&self.content, &self.selected_range).start;
            self.apply_selection(None, start, None, window, cx);
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let offset = next_boundary(&self.content, self.cursor_offset());
            self.apply_selection(None, offset, None, window, cx);
        } else {
            let end = clamp_range(&self.content, &self.selected_range).end;
            self.apply_selection(None, end, None, window, cx);
        }
    }

    fn up(&mut self, _: &Up, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(-1, false, window, cx);
    }

    fn down(&mut self, _: &Down, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(1, false, window, cx);
    }

    fn move_vertical(
        &mut self,
        delta: isize,
        select: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let base = self.cursor_offset();
        let (_, col) = line_col(&self.content, base);
        let preferred = self.preferred_col.unwrap_or(col);
        let target = offset_for_vertical_move(&self.content, base, delta, preferred);
        if select {
            let anchor = self.selection_anchor_offset();
            self.apply_selection(Some(anchor), target, Some(preferred), window, cx);
        } else {
            self.apply_selection(None, target, Some(preferred), window, cx);
        }
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        let offset = line_start_offset(&self.content, self.cursor_offset());
        self.apply_selection(None, offset, None, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        let offset = line_end_offset(&self.content, self.cursor_offset());
        self.apply_selection(None, offset, None, window, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        let anchor = self.selection_anchor_offset();
        let offset = previous_boundary(&self.content, self.cursor_offset());
        self.apply_selection(Some(anchor), offset, None, window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        let anchor = self.selection_anchor_offset();
        let offset = next_boundary(&self.content, self.cursor_offset());
        self.apply_selection(Some(anchor), offset, None, window, cx);
    }

    fn select_up(&mut self, _: &SelectUp, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(-1, true, window, cx);
    }

    fn select_down(&mut self, _: &SelectDown, window: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(1, true, window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.select_all_text(window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            let range = clamp_range(&self.content, &self.selected_range);
            self.replace_range(range, "", true, window, cx);
            return;
        }
        let cursor = self.cursor_offset();
        let prev = previous_boundary(&self.content, cursor);
        if prev != cursor {
            self.replace_range(prev..cursor, "", true, window, cx);
        }
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            let range = clamp_range(&self.content, &self.selected_range);
            self.replace_range(range, "", true, window, cx);
            return;
        }
        let cursor = self.cursor_offset();
        let next = next_boundary(&self.content, cursor);
        if next != cursor {
            self.replace_range(cursor..next, "", true, window, cx);
        }
    }

    fn enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_selection_with("\n", window, cx);
    }

    fn tab(&mut self, _: &Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_selection_with("    ", window, cx);
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        self.paste_clipboard(window, cx);
    }

    fn copy(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        self.copy_selection(cx);
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        self.cut_selection(window, cx);
    }

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let Some((content, selection)) = undo_transition(
            &mut self.undo_stack,
            &mut self.redo_stack,
            &self.content,
            self.selected_range.clone(),
        ) else {
            return;
        };
        self.restore_snapshot(content, selection, window, cx);
    }

    fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        if self.read_only {
            return;
        }
        let Some((content, selection)) = redo_transition(
            &mut self.undo_stack,
            &mut self.redo_stack,
            &self.content,
            self.selected_range.clone(),
        ) else {
            return;
        };
        self.restore_snapshot(content, selection, window, cx);
    }

    fn restore_snapshot(
        &mut self,
        content: String,
        selection: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.content = content;
        let selection = clamp_range(&self.content, &selection);
        self.selected_range = selection;
        self.selection_reversed = false;
        self.selection_anchor = None;
        self.preferred_col = None;
        self.marked_range = None;
        self.after_edit(window, cx);
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        self.is_selecting = true;
        if let Some(offset) = self.offset_for_window_point(event.position) {
            let anchor = if event.modifiers.shift {
                Some(self.selection_anchor_offset())
            } else {
                Some(offset)
            };
            self.apply_selection(anchor, offset, None, window, cx);
        }
    }

    fn on_mouse_down_right(
        &mut self,
        event: &MouseDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.emit(EditorEvent::ContextMenu(event.position));
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_selecting
            && let Some(offset) = self.offset_for_window_point(event.position)
        {
            let anchor = self.selection_anchor.unwrap_or(offset);
            self.apply_selection(Some(anchor), offset, None, window, cx);
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _cx: &mut Context<Self>) {
        self.is_selecting = false;
    }
}

struct EditorElement {
    editor: Entity<Editor>,
}

struct EditorPrepaint {
    lines: Vec<ShapedLine>,
    line_ranges: Vec<Range<usize>>,
    line_height: Pixels,
    selection: Vec<PaintQuad>,
    cursor: Option<PaintQuad>,
}

impl Element for EditorElement {
    type RequestLayoutState = EditorShape;
    type PrepaintState = EditorPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let shape = {
            let editor = self.editor.read(cx);
            shape_editor_content(&editor.content, editor.syntax, editor.theme, window)
        };
        let max_width = shape
            .lines
            .iter()
            .map(|line| line.width())
            .fold(px(0.0), |acc, width| if width > acc { width } else { acc });
        let width = if max_width < px(1.0) {
            px(1.0)
        } else {
            max_width
        } + px(2.0);
        let height = shape.line_height * shape.lines.len().max(1) as f32;
        let mut style = Style::default();
        style.size.width = width.into();
        style.size.height = height.into();
        (window.request_layout(style, [], cx), shape)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let lines = std::mem::take(&mut request_layout.lines);
        let line_ranges = std::mem::take(&mut request_layout.line_ranges);
        let line_height = request_layout.line_height;

        let (selected_range, cursor_offset, theme, focused) = {
            let editor = self.editor.read(cx);
            (
                editor.selected_range.clone(),
                editor.cursor_offset(),
                editor.theme,
                editor.focus_handle.is_focused(window),
            )
        };

        let mut selection = Vec::new();
        if selected_range.start < selected_range.end {
            for (index, line) in lines.iter().enumerate() {
                let Some(range) = line_ranges.get(index) else {
                    continue;
                };
                let line_len = range.end - range.start;
                if line_len == 0 {
                    continue;
                }
                if selected_range.end <= range.start || selected_range.start >= range.end {
                    continue;
                }
                let start_in_line = if selected_range.start <= range.start {
                    0
                } else {
                    (selected_range.start - range.start).min(line_len)
                };
                let end_in_line = if selected_range.end >= range.end {
                    line_len
                } else {
                    (selected_range.end - range.start).min(line_len)
                };
                if start_in_line >= end_in_line {
                    continue;
                }
                let x1 = line.x_for_index(start_in_line);
                let x2 = line.x_for_index(end_in_line);
                if x2 <= x1 {
                    continue;
                }
                let y = bounds.top() + line_height * index as f32;
                selection.push(fill(
                    Bounds::new(point(bounds.left() + x1, y), size(x2 - x1, line_height)),
                    theme.selection,
                ));
            }
        }

        let cursor = if focused && !lines.is_empty() {
            let mut line_index = line_ranges.len().saturating_sub(1);
            for (index, range) in line_ranges.iter().enumerate() {
                if cursor_offset <= range.end {
                    line_index = index;
                    break;
                }
            }
            let line_index = line_index.min(lines.len().saturating_sub(1));
            let range = &line_ranges[line_index];
            let in_line = cursor_offset
                .saturating_sub(range.start)
                .min(range.end.saturating_sub(range.start));
            let x = lines[line_index].x_for_index(in_line);
            let y = bounds.top() + line_height * line_index as f32;
            Some(fill(
                Bounds::new(point(bounds.left() + x, y), size(px(2.0), line_height)),
                theme.text,
            ))
        } else {
            None
        };

        EditorPrepaint {
            lines,
            line_ranges,
            line_height,
            selection,
            cursor,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.editor.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );

        for quad in std::mem::take(&mut prepaint.selection) {
            window.paint_quad(quad);
        }
        let line_height = prepaint.line_height;
        for (index, line) in prepaint.lines.iter().enumerate() {
            let origin = point(bounds.left(), bounds.top() + line_height * index as f32);
            line.paint(origin, line_height, TextAlign::Left, None, window, cx)
                .ok();
        }
        if let Some(cursor) = prepaint.cursor.take() {
            window.paint_quad(cursor);
        }

        let lines = std::mem::take(&mut prepaint.lines);
        let line_ranges = std::mem::take(&mut prepaint.line_ranges);
        self.editor.update(cx, |editor, _cx| {
            editor.last_layout = Some(EditorLayout {
                lines,
                line_ranges,
                line_height,
            });
            editor.last_bounds = Some(bounds);
        });
    }
}

impl Render for Editor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        div()
            .id("editor")
            .key_context("Editor")
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::format_bold))
            .on_action(cx.listener(Self::format_italic))
            .on_action(cx.listener(Self::format_link))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::tab))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down_right))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .size_full()
            .bg(theme.editor_bg)
            .text_color(theme.text)
            .overflow_scroll()
            .track_scroll(&self.scroll_handle)
            .child(div().p(px(12.0)).child(EditorElement {
                editor: cx.entity(),
            }))
    }
}

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = clamp_range(
            &self.content,
            &range_from_utf16(&self.content, &range_utf16),
        );
        actual_range.replace(range_to_utf16(&self.content, &range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: range_to_utf16(&self.content, &self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| range_to_utf16(&self.content, range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        self.emit_changed(cx);
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range| range_from_utf16(&self.content, range))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());
        self.marked_range = None;
        self.replace_range(range, new_text, true, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only {
            return;
        }
        let original_content = self.content.clone();
        let range = range_utf16
            .as_ref()
            .map(|range| range_from_utf16(&original_content, range))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());
        let range = clamp_range(&original_content, &range);
        if range.is_empty() && new_text.is_empty() {
            return;
        }
        push_undo(
            &mut self.undo_stack,
            &original_content,
            self.selected_range.clone(),
        );
        self.redo_stack.clear();

        let (new_content, _) = if new_text.is_empty() {
            apply_delete(&original_content, range.clone())
        } else {
            apply_insert(&original_content, range.clone(), new_text)
        };
        self.content = new_content;
        if new_text.is_empty() {
            self.marked_range = None;
        } else {
            self.marked_range = Some(range.start..range.start + new_text.len());
        }

        let insertion_start_utf16 = offset_to_utf16(&original_content, range.start);
        let inserted_len_utf16 = new_text.encode_utf16().count();
        let selected = new_selected_range_utf16
            .map(|selected| {
                let start = insertion_start_utf16 + selected.start.min(inserted_len_utf16);
                let end = insertion_start_utf16 + selected.end.min(inserted_len_utf16);
                clamp_range(
                    &self.content,
                    &range_from_utf16(&self.content, &(start..end)),
                )
            })
            .unwrap_or_else(|| {
                let cursor = range.start + new_text.len();
                cursor..cursor
            });
        self.selected_range = selected;
        self.selection_reversed = false;
        self.selection_anchor = None;
        self.preferred_col = None;
        self.after_edit(window, cx);
    }

    fn paste(&mut self, item: ClipboardItem, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.replace_selection_with(&text, window, cx);
        }
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.last_layout.as_ref()?;
        if layout.lines.is_empty() {
            return None;
        }
        let range = clamp_range(
            &self.content,
            &range_from_utf16(&self.content, &range_utf16),
        );
        let (_start_line, start_x, start_y) = self.local_point_for_offset(range.start, layout);
        let (_end_line, end_x, end_y) = self.local_point_for_offset(range.end, layout);
        let top = element_bounds.top() + start_y;
        let bottom = element_bounds.top() + end_y + layout.line_height;
        let left_x = start_x.min(end_x);
        let mut right_x = start_x.max(end_x);
        if right_x <= left_x {
            right_x = left_x + px(1.0);
        }
        Some(Bounds::from_corners(
            point(element_bounds.left() + left_x, top),
            point(element_bounds.left() + right_x, bottom),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        let Some(layout) = self.last_layout.as_ref() else {
            return Vec::new();
        };
        if layout.lines.is_empty() {
            return Vec::new();
        }
        let range = clamp_range(
            &self.content,
            &range_from_utf16(&self.content, &range_utf16),
        );
        let mut bounds = Vec::new();
        for (index, line) in layout.lines.iter().enumerate() {
            let Some(line_range) = layout.line_ranges.get(index) else {
                continue;
            };
            let line_len = line_range.end - line_range.start;
            if line_len == 0 {
                continue;
            }
            if range.end <= line_range.start || range.start >= line_range.end {
                continue;
            }
            let start_in_line = if range.start <= line_range.start {
                0
            } else {
                (range.start - line_range.start).min(line_len)
            };
            let end_in_line = if range.end >= line_range.end {
                line_len
            } else {
                (range.end - line_range.start).min(line_len)
            };
            if start_in_line >= end_in_line {
                continue;
            }
            let x1 = line.x_for_index(start_in_line);
            let x2 = line.x_for_index(end_in_line);
            if x2 <= x1 {
                continue;
            }
            let y = element_bounds.top() + layout.line_height * index as f32;
            bounds.push(Bounds::new(
                point(element_bounds.left() + x1, y),
                size(x2 - x1, layout.line_height),
            ));
        }
        bounds
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let bounds = self.last_bounds.as_ref()?;
        if !bounds.contains(&point) {
            return None;
        }
        let offset = self.offset_for_window_point(point)?;
        Some(offset_to_utf16(&self.content, offset))
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = clamp_range(
            &self.content,
            &range_from_utf16(&self.content, &range_utf16),
        );
        self.selected_range = range.clone();
        self.selection_reversed = false;
        self.selection_anchor = Some(range.start);
        window.notify_text_selection_changed(&self.focus_handle);
        self.ensure_cursor_visible();
        self.emit_changed(cx);
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }
}

// ---------------------------------------------------------------------------
// Single-line prompt input entity
// ---------------------------------------------------------------------------

/// Single-line input used by modals, search, and the command palette.
///
/// Every content or selection change calls `Context::notify`, so observers
/// registered with `cx.observe` / `cx.observe_in` can drive live filtering.
pub struct PromptInput {
    content: String,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    focus_handle: FocusHandle,
    last_layout: Option<ShapedLine>,
    last_bounds: Option<Bounds<Pixels>>,
    theme: Theme,
}

impl Focusable for PromptInput {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl PromptInput {
    pub fn new(initial: impl Into<String>, theme: Theme, cx: &mut Context<Self>) -> Self {
        let content = initial.into();
        let len = content.len();
        Self {
            content,
            selected_range: 0..len,
            selection_reversed: false,
            marked_range: None,
            focus_handle: cx.focus_handle(),
            last_layout: None,
            last_bounds: None,
            theme,
        }
    }

    pub fn value(&self) -> &str {
        &self.content
    }

    /// Replaces the entire value, moves the cursor to the end, and notifies
    /// observers so live search/palette filtering can react.
    pub fn set_value(
        &mut self,
        value: impl Into<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let content = value.into();
        let len = content.len();
        self.content = content;
        self.selected_range = len..len;
        self.selection_reversed = false;
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    pub fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_value(String::new(), window, cx);
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn replace_range(
        &mut self,
        range: Range<usize>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text: String = text
            .chars()
            .map(|ch| if ch == '\n' || ch == '\r' { ' ' } else { ch })
            .collect();
        let range = clamp_range(&self.content, &range);
        let (content, selection) = apply_insert(&self.content, range, &text);
        self.content = content;
        self.selected_range = selection;
        self.selection_reversed = false;
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn apply_selection(
        &mut self,
        anchor: Option<usize>,
        cursor: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let cursor = clamp_to_char_boundary(&self.content, cursor.min(self.content.len()));
        match anchor {
            Some(anchor) => {
                let anchor = clamp_to_char_boundary(&self.content, anchor.min(self.content.len()));
                self.selected_range = anchor.min(cursor)..anchor.max(cursor);
                self.selection_reversed = cursor < anchor;
            }
            None => {
                self.selected_range = cursor..cursor;
                self.selection_reversed = false;
            }
        }
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let offset = previous_boundary(&self.content, self.cursor_offset());
            self.apply_selection(None, offset, window, cx);
        } else {
            let start = clamp_range(&self.content, &self.selected_range).start;
            self.apply_selection(None, start, window, cx);
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let offset = next_boundary(&self.content, self.cursor_offset());
            self.apply_selection(None, offset, window, cx);
        } else {
            let end = clamp_range(&self.content, &self.selected_range).end;
            self.apply_selection(None, end, window, cx);
        }
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_selection(None, 0, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        let len = self.content.len();
        self.apply_selection(None, len, window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        let len = self.content.len();
        self.apply_selection(Some(0), len, window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            let range = clamp_range(&self.content, &self.selected_range);
            self.replace_range(range, "", window, cx);
            return;
        }
        let cursor = self.cursor_offset();
        let prev = previous_boundary(&self.content, cursor);
        if prev != cursor {
            self.replace_range(prev..cursor, "", window, cx);
        }
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            let range = clamp_range(&self.content, &self.selected_range);
            self.replace_range(range, "", window, cx);
            return;
        }
        let cursor = self.cursor_offset();
        let next = next_boundary(&self.content, cursor);
        if next != cursor {
            self.replace_range(cursor..next, "", window, cx);
        }
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let range = clamp_range(&self.content, &self.selected_range);
            self.replace_range(range, &text, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            let range = clamp_range(&self.content, &self.selected_range);
            if !range.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(self.content[range].to_string()));
            }
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            let range = clamp_range(&self.content, &self.selected_range);
            if !range.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(
                    self.content[range.clone()].to_string(),
                ));
                self.replace_range(range, "", window, cx);
            }
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        let Some(layout) = self.last_layout.as_ref() else {
            return;
        };
        let Some(bounds) = self.last_bounds.as_ref() else {
            return;
        };
        let relative_x = event.position.x - bounds.left();
        let offset = layout
            .closest_index_for_x(relative_x)
            .min(self.content.len());
        self.apply_selection(None, offset, window, cx);
    }
}

impl EntityInputHandler for PromptInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = clamp_range(
            &self.content,
            &range_from_utf16(&self.content, &range_utf16),
        );
        actual_range.replace(range_to_utf16(&self.content, &range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: range_to_utf16(&self.content, &self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| range_to_utf16(&self.content, range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range| range_from_utf16(&self.content, range))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());
        self.replace_range(range, new_text, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let original_content = self.content.clone();
        let range = range_utf16
            .as_ref()
            .map(|range| range_from_utf16(&original_content, range))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selected_range.clone());
        let range = clamp_range(&original_content, &range);
        let sanitized: String = new_text
            .chars()
            .map(|ch| if ch == '\n' || ch == '\r' { ' ' } else { ch })
            .collect();
        let (new_content, _) = apply_insert(&original_content, range.clone(), &sanitized);
        self.content = new_content;
        if sanitized.is_empty() {
            self.marked_range = None;
        } else {
            self.marked_range = Some(range.start..range.start + sanitized.len());
        }
        let insertion_start_utf16 = offset_to_utf16(&original_content, range.start);
        let inserted_len_utf16 = sanitized.encode_utf16().count();
        let selected = new_selected_range_utf16
            .map(|selected| {
                let start = insertion_start_utf16 + selected.start.min(inserted_len_utf16);
                let end = insertion_start_utf16 + selected.end.min(inserted_len_utf16);
                clamp_range(
                    &self.content,
                    &range_from_utf16(&self.content, &(start..end)),
                )
            })
            .unwrap_or_else(|| {
                let cursor = range.start + sanitized.len();
                cursor..cursor
            });
        self.selected_range = selected;
        self.selection_reversed = false;
        window.notify_text_input_changed(&self.focus_handle);
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.last_layout.as_ref()?;
        let range = clamp_range(
            &self.content,
            &range_from_utf16(&self.content, &range_utf16),
        );
        let x1 = layout.x_for_index(range.start.min(layout.len()));
        let x2 = layout.x_for_index(range.end.min(layout.len()));
        let left_x = x1.min(x2);
        let mut right_x = x1.max(x2);
        if right_x <= left_x {
            right_x = left_x + px(1.0);
        }
        Some(Bounds::from_corners(
            point(element_bounds.left() + left_x, element_bounds.top()),
            point(
                element_bounds.left() + right_x,
                element_bounds.top() + px(PROMPT_LINE_HEIGHT),
            ),
        ))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, element_bounds, _window, _cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let bounds = self.last_bounds.as_ref()?;
        let layout = self.last_layout.as_ref()?;
        if !bounds.contains(&point) {
            return None;
        }
        let relative_x = point.x - bounds.left();
        let offset = layout
            .closest_index_for_x(relative_x)
            .min(self.content.len());
        Some(offset_to_utf16(&self.content, offset))
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = clamp_range(
            &self.content,
            &range_from_utf16(&self.content, &range_utf16),
        );
        self.selected_range = range;
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }
}

struct PromptInputElement {
    input: Entity<PromptInput>,
}

struct PromptPrepaint {
    line: ShapedLine,
    selection: Option<PaintQuad>,
    cursor: Option<PaintQuad>,
}

impl Element for PromptInputElement {
    type RequestLayoutState = ();
    type PrepaintState = PromptPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.size.height = px(PROMPT_LINE_HEIGHT).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let (content, selected_range, selection_reversed, theme, focused) = {
            let input = self.input.read(cx);
            (
                input.content.clone(),
                input.selected_range.clone(),
                input.selection_reversed,
                input.theme,
                input.focus_handle.is_focused(window),
            )
        };
        let base_font = window.text_style().font();
        let text: SharedString = SharedString::from(content.clone());
        let mut runs = Vec::new();
        push_run(&mut runs, content.len(), &base_font, theme.text.into());
        let line = window
            .text_system()
            .shape_line(text, px(PROMPT_FONT_SIZE), &runs, None);
        let cursor_offset = if selection_reversed {
            selected_range.start
        } else {
            selected_range.end
        };
        let selection = if selected_range.start < selected_range.end {
            let x1 = line.x_for_index(selected_range.start.min(content.len()));
            let x2 = line.x_for_index(selected_range.end.min(content.len()));
            if x2 > x1 {
                Some(fill(
                    Bounds::new(
                        point(bounds.left() + x1, bounds.top()),
                        size(x2 - x1, px(PROMPT_LINE_HEIGHT)),
                    ),
                    theme.selection,
                ))
            } else {
                None
            }
        } else {
            None
        };
        let cursor = if focused {
            let x = line.x_for_index(cursor_offset.min(content.len()));
            Some(fill(
                Bounds::new(
                    point(bounds.left() + x, bounds.top()),
                    size(px(1.5), px(PROMPT_LINE_HEIGHT)),
                ),
                theme.text,
            ))
        } else {
            None
        };
        PromptPrepaint {
            line,
            selection,
            cursor,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        if let Some(selection) = prepaint.selection.take() {
            window.paint_quad(selection);
        }
        prepaint
            .line
            .paint(
                bounds.origin,
                px(PROMPT_LINE_HEIGHT),
                TextAlign::Left,
                None,
                window,
                cx,
            )
            .ok();
        if let Some(cursor) = prepaint.cursor.take() {
            window.paint_quad(cursor);
        }
        let line = std::mem::take(&mut prepaint.line);
        self.input.update(cx, |input, _cx| {
            input.last_layout = Some(line);
            input.last_bounds = Some(bounds);
        });
    }
}

impl Render for PromptInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        div()
            .id("prompt-input")
            .key_context("PromptInput")
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .w_full()
            .h(px(32.0))
            .px_2()
            .flex()
            .items_center()
            .bg(theme.editor_bg)
            .border_1()
            .border_color(theme.border)
            .rounded_sm()
            .child(PromptInputElement { input: cx.entity() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_conversions_handle_multibyte_text() {
        let text = "aé🙂漢";
        assert_eq!(offset_from_utf16(text, 0), 0);
        assert_eq!(offset_from_utf16(text, 1), 1);
        assert_eq!(offset_from_utf16(text, 2), 3);
        assert_eq!(offset_from_utf16(text, 4), 7);
        assert_eq!(offset_from_utf16(text, 5), 10);
        assert_eq!(offset_to_utf16(text, 0), 0);
        assert_eq!(offset_to_utf16(text, 1), 1);
        assert_eq!(offset_to_utf16(text, 3), 2);
        assert_eq!(offset_to_utf16(text, 7), 4);
        assert_eq!(offset_to_utf16(text, 10), 5);
        assert_eq!(range_from_utf16(text, &(1..4)), 1..7);
        assert_eq!(range_to_utf16(text, &(1..7)), 1..4);
    }

    #[test]
    fn line_and_column_round_trip() {
        let text = "first\nsecond line\n\nlast";
        assert_eq!(line_col(text, 0), (1, 1));
        assert_eq!(line_col(text, 5), (1, 6));
        assert_eq!(line_col(text, 6), (2, 1));
        assert_eq!(line_col(text, 17), (2, 12));
        assert_eq!(line_col(text, 18), (3, 1));
        assert_eq!(line_col(text, 19), (4, 1));
        assert_eq!(line_col(text, text.len()), (4, 5));

        assert_eq!(line_start_offset(text, 10), 6);
        assert_eq!(line_end_offset(text, 10), 17);
        assert_eq!(line_start_offset(text, 18), 18);
        assert_eq!(line_end_offset(text, 18), 18);
        assert_eq!(line_count(text), 4);
        assert_eq!(offset_from_line_col(text, 2, 7), 12);
        assert_eq!(offset_from_line_col(text, 1, 100), 5);
    }

    #[test]
    fn offset_for_line_clamps_and_finds_line_starts() {
        let text = "first\nsecond\n\nlast";
        assert_eq!(offset_for_line(text, 0), 0);
        assert_eq!(offset_for_line(text, 1), 0);
        assert_eq!(offset_for_line(text, 2), 6);
        assert_eq!(offset_for_line(text, 3), 13);
        assert_eq!(offset_for_line(text, 4), 14);
        assert_eq!(offset_for_line(text, 999), 14);
        assert_eq!(offset_for_line("", 5), 0);
    }

    #[test]
    fn vertical_moves_preserve_preferred_column() {
        let text = "abcdef\nx\nabcdef";
        let from_end = offset_from_line_col(text, 1, 5);
        let down = offset_for_vertical_move(text, from_end, 1, 5);
        assert_eq!(line_col(text, down), (2, 2));
        let down_again = offset_for_vertical_move(text, down, 1, 5);
        assert_eq!(line_col(text, down_again), (3, 5));
        let up = offset_for_vertical_move(text, down_again, -10, 5);
        assert_eq!(line_col(text, up), (1, 5));
    }

    #[test]
    fn insert_and_delete_edit_content() {
        let text = "hello world";
        let (inserted, selection) = apply_insert(text, 5..5, ",");
        assert_eq!(inserted, "hello, world");
        assert_eq!(selection, 6..6);

        let (replaced, selection) = apply_insert(&inserted, 0..5, "bye");
        assert_eq!(replaced, "bye, world");
        assert_eq!(selection, 3..3);

        let (deleted, selection) = apply_delete(&replaced, 3..5);
        assert_eq!(deleted, "byeworld");
        assert_eq!(selection, 3..3);

        let (clamped, _) = apply_delete("abc", 1..999);
        assert_eq!(clamped, "a");
    }

    #[test]
    fn undo_redo_transitions_restore_snapshots() {
        let mut undo = Vec::new();
        let mut redo = Vec::new();
        push_undo(&mut undo, "one", 1..1);
        push_undo(&mut undo, "two", 2..2);

        let snapshot = undo_transition(&mut undo, &mut redo, "three", 3..3).unwrap();
        assert_eq!(snapshot, ("two".to_string(), 2..2));
        assert_eq!(redo, vec![("three".to_string(), 3..3)]);

        let snapshot = redo_transition(&mut undo, &mut redo, "two", 2..2).unwrap();
        assert_eq!(snapshot, ("three".to_string(), 3..3));
        assert_eq!(undo.last(), Some(&("two".to_string(), 2..2)));

        let mut large = Vec::new();
        for index in 0..(UNDO_LIMIT + 5) {
            push_undo(&mut large, &format!("{index}"), 0..0);
        }
        assert_eq!(large.len(), UNDO_LIMIT);
        assert_eq!(large[0].0, "5");
    }

    #[test]
    fn markdown_runs_cover_multibyte_lines_without_panicking() {
        let theme = Theme::dark();
        let font = Font::default();
        let mut in_fence = false;
        for line in [
            "# heading",
            "plain **bold** _italic_ `code` [link](url)",
            "héllo **wörld** 漢字",
            "```",
            "inside fence 漢",
            "```",
        ] {
            let runs = markdown_line_runs(line, &font, &theme, &mut in_fence);
            assert_eq!(runs.iter().map(|run| run.len).sum::<usize>(), line.len());
        }
        assert!(!in_fence);
    }
}
