//! Pure Markdown formatting transformations applied to editor selections.

use std::ops::Range;

/// Formatting commands exposed by the toolbar and keyboard shortcuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatAction {
    Bold,
    Italic,
    Strikethrough,
    InlineCode,
    CodeBlock,
    Heading1,
    Heading2,
    Heading3,
    BulletList,
    NumberedList,
    TaskList,
    Quote,
    Link,
}

/// Applies a Markdown formatting action to `content` over `selection`.
///
/// Indices are UTF-8 byte offsets. Selections are clamped to char boundaries
/// and the returned selection always references valid boundaries in the
/// returned content.
pub fn apply_format(
    content: &str,
    selection: Range<usize>,
    action: FormatAction,
) -> (String, Range<usize>) {
    let range = normalize_selection(content, selection);
    match action {
        FormatAction::Bold => apply_inline(content, range, "**", "**"),
        FormatAction::Italic => apply_inline(content, range, "*", "*"),
        FormatAction::Strikethrough => apply_inline(content, range, "~~", "~~"),
        FormatAction::InlineCode => apply_inline(content, range, "`", "`"),
        FormatAction::CodeBlock => apply_code_block(content, range),
        FormatAction::Heading1 => apply_heading(content, range, 1),
        FormatAction::Heading2 => apply_heading(content, range, 2),
        FormatAction::Heading3 => apply_heading(content, range, 3),
        FormatAction::BulletList => apply_simple_prefix(content, range, SimplePrefix::Bullet),
        FormatAction::NumberedList => apply_numbered_list(content, range),
        FormatAction::TaskList => apply_simple_prefix(content, range, SimplePrefix::Task),
        FormatAction::Quote => apply_simple_prefix(content, range, SimplePrefix::Quote),
        FormatAction::Link => apply_link(content, range),
    }
}

fn clamp_boundary(content: &str, offset: usize) -> usize {
    let mut offset = offset.min(content.len());
    while offset > 0 && !content.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

fn normalize_selection(content: &str, selection: Range<usize>) -> Range<usize> {
    let start = clamp_boundary(content, selection.start);
    let end = clamp_boundary(content, selection.end);
    if start <= end { start..end } else { end..start }
}

fn allow_full_unwrap(selected: &str, marker: &str) -> bool {
    if marker != "*" {
        return true;
    }
    !(selected.starts_with("**")
        && selected.ends_with("**")
        && !selected.starts_with("***")
        && !selected.ends_with("***"))
}

fn allow_surround_unwrap(before: &str, after: &str, marker: &str) -> bool {
    if marker != "*" {
        return true;
    }
    let bold_before = before.ends_with("**") && !before.ends_with("***");
    let bold_after = after.starts_with("**") && !after.starts_with("***");
    !(bold_before && bold_after)
}

fn apply_inline(
    content: &str,
    range: Range<usize>,
    open: &str,
    close: &str,
) -> (String, Range<usize>) {
    let start = range.start;
    let end = range.end;
    if start == end {
        let mut new = String::with_capacity(content.len() + open.len() + close.len());
        new.push_str(&content[..start]);
        new.push_str(open);
        new.push_str(close);
        new.push_str(&content[start..]);
        let cursor = start + open.len();
        return (new, cursor..cursor);
    }

    let selected = &content[start..end];
    if selected.len() >= open.len() + close.len()
        && selected.starts_with(open)
        && selected.ends_with(close)
        && allow_full_unwrap(selected, open)
    {
        let inner = &selected[open.len()..selected.len() - close.len()];
        let mut new = String::with_capacity(content.len() - open.len() - close.len());
        new.push_str(&content[..start]);
        new.push_str(inner);
        new.push_str(&content[end..]);
        return (new, start..start + inner.len());
    }

    let before = &content[..start];
    let after = &content[end..];
    if before.ends_with(open)
        && after.starts_with(close)
        && allow_surround_unwrap(before, after, open)
    {
        let new_start = start - open.len();
        let new_end = end - open.len();
        let mut new = String::with_capacity(content.len() - open.len() - close.len());
        new.push_str(&content[..new_start]);
        new.push_str(selected);
        new.push_str(&content[end + close.len()..]);
        return (new, new_start..new_end);
    }

    let mut new = String::with_capacity(content.len() + open.len() + close.len());
    new.push_str(before);
    new.push_str(open);
    new.push_str(selected);
    new.push_str(close);
    new.push_str(after);
    let new_start = start + open.len();
    let new_end = new_start + selected.len();
    (new, new_start..new_end)
}

fn line_start(content: &str, offset: usize) -> usize {
    let offset = offset.min(content.len());
    content[..offset].rfind('\n').map_or(0, |index| index + 1)
}

fn line_end(content: &str, offset: usize) -> usize {
    let offset = offset.min(content.len());
    content[offset..]
        .find('\n')
        .map_or(content.len(), |index| offset + index)
}

/// Returns the line block touched by `range`, excluding a trailing line that
/// the selection only reaches at its start.
fn line_block(content: &str, range: &Range<usize>) -> (usize, usize, Vec<String>) {
    let block_start = line_start(content, range.start);
    let last_offset = if range.end > range.start {
        range.end - 1
    } else {
        range.start
    };
    let block_end = line_end(content, last_offset);
    let lines = content[block_start..block_end]
        .split('\n')
        .map(str::to_string)
        .collect();
    (block_start, block_end, lines)
}

fn replace_block(content: &str, block_start: usize, block_end: usize, new_block: &str) -> String {
    let mut output =
        String::with_capacity(content.len() - (block_end - block_start) + new_block.len());
    output.push_str(&content[..block_start]);
    output.push_str(new_block);
    output.push_str(&content[block_end..]);
    output
}

fn active_line_indices(lines: &[String]) -> Vec<usize> {
    let multiline = lines.len() > 1;
    let active: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| !(multiline && line.is_empty()))
        .map(|(index, _)| index)
        .collect();
    active
}

fn cursor_after_prefix_change(
    old_line: &str,
    new_line: &str,
    old_prefix_len: usize,
    new_prefix_len: usize,
    old_offset_in_line: usize,
) -> usize {
    let old_len = old_line.len();
    let old_prefix_len = old_prefix_len.min(old_len);
    let new_prefix_len = new_prefix_len.min(new_line.len());
    let relative = old_offset_in_line.min(old_len);
    if relative <= old_prefix_len {
        new_prefix_len
    } else {
        (relative - old_prefix_len + new_prefix_len).min(new_line.len())
    }
}

fn selection_after_block_change(
    content: &str,
    range: Range<usize>,
    block_start: usize,
    new_block: &str,
    old_lines: &[String],
    new_lines: &[String],
    prefix_deltas: &[(usize, usize)],
) -> Range<usize> {
    if range.is_empty() {
        let old_line = old_lines.first().map_or("", String::as_str);
        let new_line = new_lines.first().map_or("", String::as_str);
        let (old_prefix_len, new_prefix_len) = prefix_deltas.first().copied().unwrap_or((0, 0));
        let relative = range.start.saturating_sub(block_start);
        let cursor = block_start
            + cursor_after_prefix_change(
                old_line,
                new_line,
                old_prefix_len,
                new_prefix_len,
                relative,
            );
        let cursor = clamp_boundary(content, cursor);
        cursor..cursor
    } else {
        let end = clamp_boundary(content, block_start + new_block.len());
        block_start..end
    }
}

fn heading_prefix_len(line: &str) -> usize {
    let hashes = line.bytes().take_while(|byte| *byte == b'#').count();
    if (1..=6).contains(&hashes) && line.as_bytes().get(hashes) == Some(&b' ') {
        hashes + 1
    } else {
        0
    }
}

fn apply_heading(content: &str, range: Range<usize>, level: usize) -> (String, Range<usize>) {
    let target = format!("{} ", "#".repeat(level));
    let (block_start, block_end, lines) = line_block(content, &range);
    let active = active_line_indices(&lines);
    if active.is_empty() {
        return (content.to_string(), range);
    }
    let toggle_off = active
        .iter()
        .all(|&index| lines[index].starts_with(&target));
    let mut new_lines = lines.clone();
    let mut prefix_deltas = vec![(0, 0); lines.len()];
    for &index in &active {
        let line = &lines[index];
        let old_prefix_len = heading_prefix_len(line);
        if toggle_off {
            let new_line = line.strip_prefix(&target).unwrap_or(line).to_string();
            new_lines[index] = new_line;
            prefix_deltas[index] = (old_prefix_len, 0);
        } else {
            let rest = &line[old_prefix_len..];
            new_lines[index] = format!("{target}{rest}");
            prefix_deltas[index] = (old_prefix_len, target.len());
        }
    }
    let new_block = new_lines.join("\n");
    let new_content = replace_block(content, block_start, block_end, &new_block);
    let selection = selection_after_block_change(
        &new_content,
        range,
        block_start,
        &new_block,
        &lines,
        &new_lines,
        &prefix_deltas,
    );
    (new_content, selection)
}

#[derive(Clone, Copy)]
enum SimplePrefix {
    Bullet,
    Task,
    Quote,
}

fn task_prefix_len(line: &str) -> Option<usize> {
    ["- [ ] ", "- [x] ", "- [X] "]
        .into_iter()
        .find_map(|prefix| line.starts_with(prefix).then_some(prefix.len()))
}

fn numbered_prefix_len(line: &str) -> Option<usize> {
    let digits = line
        .bytes()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if digits == 0 {
        return None;
    }
    let bytes = line.as_bytes();
    if bytes.get(digits) == Some(&b'.') && bytes.get(digits + 1) == Some(&b' ') {
        Some(digits + 2)
    } else {
        None
    }
}

fn existing_list_prefix_len(line: &str) -> usize {
    if let Some(len) = task_prefix_len(line) {
        len
    } else if let Some(len) = numbered_prefix_len(line) {
        len
    } else if line.starts_with("- ") {
        2
    } else {
        0
    }
}

fn transform_simple_line(line: &str, kind: SimplePrefix) -> (String, usize, usize) {
    match kind {
        SimplePrefix::Bullet => {
            if let Some(len) = task_prefix_len(line) {
                (format!("- {}", &line[len..]), len, 2)
            } else if let Some(len) = numbered_prefix_len(line) {
                (format!("- {}", &line[len..]), len, 2)
            } else if let Some(rest) = line.strip_prefix("- ") {
                (rest.to_string(), 2, 0)
            } else {
                (format!("- {line}"), 0, 2)
            }
        }
        SimplePrefix::Task => {
            if let Some(len) = task_prefix_len(line) {
                (line[len..].to_string(), len, 0)
            } else if let Some(len) = numbered_prefix_len(line) {
                (format!("- [ ] {}", &line[len..]), len, 6)
            } else if let Some(rest) = line.strip_prefix("- ") {
                (format!("- [ ] {rest}"), 2, 6)
            } else {
                (format!("- [ ] {line}"), 0, 6)
            }
        }
        SimplePrefix::Quote => {
            if let Some(rest) = line.strip_prefix("> ") {
                (rest.to_string(), 2, 0)
            } else {
                (format!("> {line}"), 0, 2)
            }
        }
    }
}

fn apply_simple_prefix(
    content: &str,
    range: Range<usize>,
    kind: SimplePrefix,
) -> (String, Range<usize>) {
    let (block_start, block_end, lines) = line_block(content, &range);
    let active = active_line_indices(&lines);
    let mut new_lines = lines.clone();
    let mut prefix_deltas = vec![(0, 0); lines.len()];
    for &index in &active {
        let (new_line, old_prefix_len, new_prefix_len) = transform_simple_line(&lines[index], kind);
        new_lines[index] = new_line;
        prefix_deltas[index] = (old_prefix_len, new_prefix_len);
    }
    let new_block = new_lines.join("\n");
    let new_content = replace_block(content, block_start, block_end, &new_block);
    let selection = selection_after_block_change(
        &new_content,
        range,
        block_start,
        &new_block,
        &lines,
        &new_lines,
        &prefix_deltas,
    );
    (new_content, selection)
}

fn apply_numbered_list(content: &str, range: Range<usize>) -> (String, Range<usize>) {
    let (block_start, block_end, lines) = line_block(content, &range);
    let active = active_line_indices(&lines);
    if active.is_empty() {
        return (content.to_string(), range);
    }
    let toggle_off = active
        .iter()
        .all(|&index| numbered_prefix_len(&lines[index]).is_some());
    let mut new_lines = lines.clone();
    let mut prefix_deltas = vec![(0, 0); lines.len()];
    for (position, &index) in active.iter().enumerate() {
        let line = &lines[index];
        if toggle_off {
            let old_prefix_len = numbered_prefix_len(line).unwrap_or(0);
            new_lines[index] = line[old_prefix_len..].to_string();
            prefix_deltas[index] = (old_prefix_len, 0);
        } else {
            let old_prefix_len = existing_list_prefix_len(line);
            let new_prefix = format!("{}. ", position + 1);
            new_lines[index] = format!("{new_prefix}{}", &line[old_prefix_len..]);
            prefix_deltas[index] = (old_prefix_len, new_prefix.len());
        }
    }
    let new_block = new_lines.join("\n");
    let new_content = replace_block(content, block_start, block_end, &new_block);
    let selection = selection_after_block_change(
        &new_content,
        range,
        block_start,
        &new_block,
        &lines,
        &new_lines,
        &prefix_deltas,
    );
    (new_content, selection)
}

fn is_fence_line(line: &str) -> bool {
    line.trim_start().starts_with("```")
}

fn apply_code_block(content: &str, range: Range<usize>) -> (String, Range<usize>) {
    let (block_start, block_end, lines) = line_block(content, &range);
    let fenced = lines.len() >= 2
        && is_fence_line(&lines[0])
        && lines.last().is_some_and(|line| is_fence_line(line));
    if fenced {
        let inner = lines[1..lines.len() - 1].join("\n");
        let new_content = replace_block(content, block_start, block_end, &inner);
        let end = clamp_boundary(&new_content, block_start + inner.len());
        (new_content, block_start..end)
    } else {
        let block = &content[block_start..block_end];
        let new_block = format!("```\n{block}\n```");
        let new_content = replace_block(content, block_start, block_end, &new_block);
        let end = clamp_boundary(&new_content, block_start + new_block.len());
        (new_content, block_start..end)
    }
}

fn unwrap_link(selected: &str) -> Option<&str> {
    if !selected.starts_with('[') || !selected.ends_with(')') {
        return None;
    }
    let close = selected.find("](")?;
    if close + 2 >= selected.len() {
        return None;
    }
    Some(&selected[1..close])
}

fn apply_link(content: &str, range: Range<usize>) -> (String, Range<usize>) {
    let start = range.start;
    let end = range.end;
    if start < end {
        let selected = &content[start..end];
        if let Some(text) = unwrap_link(selected) {
            let mut new = String::with_capacity(content.len() - selected.len() + text.len());
            new.push_str(&content[..start]);
            new.push_str(text);
            new.push_str(&content[end..]);
            return (new, start..start + text.len());
        }
        let mut new = String::with_capacity(content.len() + selected.len() + 7);
        new.push_str(&content[..start]);
        new.push('[');
        new.push_str(selected);
        new.push_str("](url)");
        new.push_str(&content[end..]);
        let url_start = start + 1 + selected.len() + 2;
        return (new, url_start..url_start + 3);
    }

    let mut new = String::with_capacity(content.len() + 7);
    new.push_str(&content[..start]);
    new.push_str("[](url)");
    new.push_str(&content[start..]);
    let url_start = start + 3;
    (new, url_start..url_start + 3)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(content: &str, range: Range<usize>, action: FormatAction) -> (String, Range<usize>) {
        let (result, selection) = apply_format(content, range, action);
        assert!(result.is_char_boundary(selection.start));
        assert!(result.is_char_boundary(selection.end));
        assert!(selection.start <= selection.end);
        assert!(selection.end <= result.len());
        (result, selection)
    }

    #[test]
    fn bold_wraps_and_unwraps_selection_and_empty_cursor() {
        let (text, sel) = apply("hello world", 0..5, FormatAction::Bold);
        assert_eq!(text, "**hello** world");
        assert_eq!(sel, 2..7);
        assert_eq!(&text[sel.clone()], "hello");

        let (text, sel) = apply("**hello** world", 0..9, FormatAction::Bold);
        assert_eq!(text, "hello world");
        assert_eq!(sel, 0..5);

        let (text, sel) = apply("**hello** world", 2..7, FormatAction::Bold);
        assert_eq!(text, "hello world");
        assert_eq!(sel, 0..5);

        let (text, sel) = apply("ab", 1..1, FormatAction::Bold);
        assert_eq!(text, "a****b");
        assert_eq!(sel, 3..3);
    }

    #[test]
    fn italic_does_not_mistake_bold_for_italic() {
        let (text, sel) = apply("**hi**", 0..6, FormatAction::Italic);
        assert_eq!(text, "***hi***");
        assert_eq!(sel, 1..7);
        assert_eq!(&text[sel], "**hi**");

        let (text, sel) = apply("***hi***", 0..8, FormatAction::Italic);
        assert_eq!(text, "**hi**");
        assert_eq!(sel, 0..6);

        let (text, _) = apply("**hi**", 2..4, FormatAction::Italic);
        assert_eq!(text, "***hi***");
    }

    #[test]
    fn strikethrough_and_inline_code_toggle() {
        let (text, sel) = apply("remove", 0..6, FormatAction::Strikethrough);
        assert_eq!(text, "~~remove~~");
        assert_eq!(sel, 2..8);
        let (text, sel) = apply(&text, 0..10, FormatAction::Strikethrough);
        assert_eq!(text, "remove");
        assert_eq!(sel, 0..6);

        let (text, sel) = apply("let x", 4..5, FormatAction::InlineCode);
        assert_eq!(text, "let `x`");
        assert_eq!(sel, 5..6);
        let (text, sel) = apply("let `x`", 4..7, FormatAction::InlineCode);
        assert_eq!(text, "let x");
        assert_eq!(sel, 4..5);
    }

    #[test]
    fn inline_actions_handle_multibyte_and_clamped_selections() {
        let content = "héllo 漢";
        let (text, sel) = apply(content, 2..4, FormatAction::Bold);
        assert_eq!(text, "h**él**lo 漢");
        assert_eq!(sel, 3..6);
        assert_eq!(&text[sel], "él");

        let (text, _) = apply(content, 0..content.len(), FormatAction::Italic);
        assert_eq!(text, "*héllo 漢*");

        let (text, sel) = apply("abc", 99..120, FormatAction::Bold);
        assert_eq!(text, "abc****");
        assert_eq!(sel, 5..5);

        let (text, sel) = apply("é", 1..2, FormatAction::Bold);
        assert_eq!(text, "**é**");
        assert_eq!(sel, 2..4);
    }

    #[test]
    fn headings_add_replace_and_toggle_off() {
        let (text, sel) = apply("Title", 2..2, FormatAction::Heading1);
        assert_eq!(text, "# Title");
        assert_eq!(sel, 4..4);

        let (text, _) = apply("# Title", 0..7, FormatAction::Heading1);
        assert_eq!(text, "Title");

        let (text, _) = apply("## Title", 0..8, FormatAction::Heading1);
        assert_eq!(text, "# Title");

        let (text, _) = apply("# Title", 0..7, FormatAction::Heading2);
        assert_eq!(text, "## Title");

        let (text, sel) = apply("a\nb", 0..3, FormatAction::Heading2);
        assert_eq!(text, "## a\n## b");
        assert_eq!(sel, 0..text.len());

        let (text, sel) = apply(
            "## a\n## b",
            0..text_len("## a\n## b"),
            FormatAction::Heading2,
        );
        assert_eq!(text, "a\nb");
        assert_eq!(sel, 0..3);

        let (text, _) = apply("# a\n## b", 0..7, FormatAction::Heading1);
        assert_eq!(text, "# a\n# b");
    }

    fn text_len(text: &str) -> usize {
        text.len()
    }

    #[test]
    fn bullet_task_quote_toggle_line_prefixes() {
        let (text, sel) = apply("a\nb", 0..3, FormatAction::BulletList);
        assert_eq!(text, "- a\n- b");
        assert_eq!(sel, 0..text.len());

        let (text, sel) = apply("- a\n- b", 0..7, FormatAction::BulletList);
        assert_eq!(text, "a\nb");
        assert_eq!(sel, 0..3);

        let (text, _) = apply("- a\nb", 0..5, FormatAction::BulletList);
        assert_eq!(text, "a\n- b");

        let (text, _) = apply("a\nb", 0..3, FormatAction::TaskList);
        assert_eq!(text, "- [ ] a\n- [ ] b");
        let (text, _) = apply("- [ ] a\n- [ ] b", 0..15, FormatAction::TaskList);
        assert_eq!(text, "a\nb");

        let (text, _) = apply("a\nb", 0..3, FormatAction::Quote);
        assert_eq!(text, "> a\n> b");
        let (text, _) = apply("> a\n> b", 0..7, FormatAction::Quote);
        assert_eq!(text, "a\nb");

        let (text, _) = apply("- a", 0..3, FormatAction::TaskList);
        assert_eq!(text, "- [ ] a");
        let (text, _) = apply("- [ ] a", 0..7, FormatAction::BulletList);
        assert_eq!(text, "- a");
    }

    #[test]
    fn numbered_list_assigns_sequential_numbers_and_strips_all() {
        let (text, sel) = apply("a\nb\nc", 0..5, FormatAction::NumberedList);
        assert_eq!(text, "1. a\n2. b\n3. c");
        assert_eq!(sel, 0..text.len());

        let (text, sel) = apply("1. a\n2. b\n3. c", 0..15, FormatAction::NumberedList);
        assert_eq!(text, "a\nb\nc");
        assert_eq!(sel, 0..5);

        let (text, _) = apply("10. a", 0..5, FormatAction::NumberedList);
        assert_eq!(text, "a");

        let (text, _) = apply("- a\nb", 0..5, FormatAction::NumberedList);
        assert_eq!(text, "1. a\n2. b");
    }

    #[test]
    fn empty_lines_and_trailing_empty_line_are_handled() {
        let (text, _) = apply("a\n", 0..2, FormatAction::BulletList);
        assert_eq!(text, "- a\n");

        let (text, _) = apply("a\n\nb", 0..4, FormatAction::BulletList);
        assert_eq!(text, "- a\n\n- b");

        let (text, sel) = apply("", 0..0, FormatAction::Heading1);
        assert_eq!(text, "# ");
        assert_eq!(sel, 2..2);

        let (text, _) = apply("a\n\nb", 0..4, FormatAction::NumberedList);
        assert_eq!(text, "1. a\n\n2. b");
    }

    #[test]
    fn code_block_wraps_and_unwraps_selected_lines() {
        let (text, sel) = apply("a\nb", 0..3, FormatAction::CodeBlock);
        assert_eq!(text, "```\na\nb\n```");
        assert_eq!(sel, 0..text.len());

        let (text, sel) = apply(&text, sel, FormatAction::CodeBlock);
        assert_eq!(text, "a\nb");
        assert_eq!(sel, 0..3);

        let (text, _) = apply("code", 0..0, FormatAction::CodeBlock);
        assert_eq!(text, "```\ncode\n```");
    }

    #[test]
    fn link_wraps_selects_url_and_toggles_off() {
        let (text, sel) = apply("text", 0..4, FormatAction::Link);
        assert_eq!(text, "[text](url)");
        assert_eq!(sel, 7..10);
        assert_eq!(&text[sel], "url");

        let (text, sel) = apply("ab", 1..1, FormatAction::Link);
        assert_eq!(text, "a[](url)b");
        assert_eq!(sel, 4..7);
        assert_eq!(&text[sel], "url");

        let (text, sel) = apply("[text](url)", 0..11, FormatAction::Link);
        assert_eq!(text, "text");
        assert_eq!(sel, 0..4);
    }
}
