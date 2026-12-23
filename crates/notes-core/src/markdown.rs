//! Markdown parser producing the shared document IR.
//!
//! Uses `pulldown-cmark` with GFM tables, strikethrough, and task lists
//! enabled. Raw HTML has no special treatment: inline HTML is kept as plain
//! text and HTML blocks become plain-text paragraphs. Soft line breaks become
//! a single space; hard line breaks become [`Inline::LineBreak`].

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::document::{Block, Document, Inline, push_inline, strip_trailing_newline};
use crate::error::Result;

/// Parses Markdown input into the shared document IR.
pub fn parse_markdown(input: &str) -> Result<Document> {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);

    let mut events = Parser::new_ext(input, options);
    let blocks = parse_blocks(&mut events, None);
    Ok(Document { blocks })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    Paragraph,
    Heading,
    BlockQuote,
    Item,
    TableCell,
    Emphasis,
    Strong,
    Strikethrough,
    Link,
    Image,
}

fn end_matches(stop: Stop, end: &TagEnd) -> bool {
    matches!(
        (stop, end),
        (Stop::Paragraph, TagEnd::Paragraph)
            | (Stop::Heading, TagEnd::Heading(_))
            | (Stop::BlockQuote, TagEnd::BlockQuote(_))
            | (Stop::Item, TagEnd::Item)
            | (Stop::TableCell, TagEnd::TableCell)
            | (Stop::Emphasis, TagEnd::Emphasis)
            | (Stop::Strong, TagEnd::Strong)
            | (Stop::Strikethrough, TagEnd::Strikethrough)
            | (Stop::Link, TagEnd::Link)
            | (Stop::Image, TagEnd::Image)
    )
}

fn heading_level_u8(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn flush_pending(blocks: &mut Vec<Block>, pending: &mut Vec<Inline>) {
    if pending.is_empty() {
        return;
    }
    let inlines = std::mem::take(pending);
    blocks.push(Block::Paragraph(inlines));
}

fn push_block(blocks: &mut Vec<Block>, pending: &mut Vec<Inline>, block: Block) {
    flush_pending(blocks, pending);
    blocks.push(block);
}

/// Parses block-level events until `stop` is reached (or input ends).
fn parse_blocks(events: &mut Parser<'_>, stop: Option<Stop>) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut pending: Vec<Inline> = Vec::new();

    while let Some(event) = events.next() {
        match event {
            Event::End(end) => {
                if let Some(expected) = stop
                    && end_matches(expected, &end)
                {
                    break;
                }
            }
            Event::Start(tag) => match tag {
                Tag::Paragraph => {
                    let inlines = parse_inlines(events, Stop::Paragraph);
                    push_block(&mut blocks, &mut pending, Block::Paragraph(inlines));
                }
                Tag::Heading { level, .. } => {
                    let inlines = parse_inlines(events, Stop::Heading);
                    push_block(
                        &mut blocks,
                        &mut pending,
                        Block::Heading {
                            level: heading_level_u8(level),
                            inlines,
                        },
                    );
                }
                Tag::BlockQuote(_) => {
                    let inner = parse_blocks(events, Some(Stop::BlockQuote));
                    push_block(&mut blocks, &mut pending, Block::BlockQuote(inner));
                }
                Tag::CodeBlock(kind) => {
                    let lang = code_block_lang(kind);
                    let code = collect_code_block(events);
                    push_block(&mut blocks, &mut pending, Block::CodeBlock { lang, code });
                }
                Tag::List(start) => {
                    let list = parse_list(events, start);
                    push_block(&mut blocks, &mut pending, list);
                }
                Tag::Item => {
                    // A stray list item outside a list: splice its blocks in.
                    let inner = parse_blocks(events, Some(Stop::Item));
                    for block in inner {
                        push_block(&mut blocks, &mut pending, block);
                    }
                }
                Tag::Table(_) => {
                    let table = parse_table(events);
                    push_block(&mut blocks, &mut pending, table);
                }
                Tag::HtmlBlock => {
                    let raw = collect_html_block(events);
                    let trimmed = raw.trim();
                    if !trimmed.is_empty() {
                        push_block(
                            &mut blocks,
                            &mut pending,
                            Block::Paragraph(vec![Inline::Text(trimmed.to_string())]),
                        );
                    }
                }
                other => {
                    // Inline tags may appear directly at block level in tight
                    // list items; unsupported block tags simply stay transparent.
                    if let Some(inline) = parse_inline_start(events, other) {
                        push_inline(&mut pending, inline);
                    }
                }
            },
            Event::Text(text) => {
                push_inline(&mut pending, Inline::Text(text.into_string()));
            }
            Event::Code(text) => {
                push_inline(&mut pending, Inline::Code(text.into_string()));
            }
            Event::InlineMath(text) | Event::DisplayMath(text) => {
                push_inline(&mut pending, Inline::Text(text.into_string()));
            }
            Event::Html(text) | Event::InlineHtml(text) => {
                push_inline(&mut pending, Inline::Text(text.into_string()));
            }
            Event::FootnoteReference(label) => {
                push_inline(&mut pending, Inline::Text(format!("[^{label}]")));
            }
            Event::SoftBreak => {
                push_inline(&mut pending, Inline::Text(" ".to_string()));
            }
            Event::HardBreak => {
                push_inline(&mut pending, Inline::LineBreak);
            }
            Event::TaskListMarker(checked) => {
                let marker = if checked { "[x] " } else { "[ ] " };
                push_inline(&mut pending, Inline::Text(marker.to_string()));
            }
            Event::Rule => {
                push_block(&mut blocks, &mut pending, Block::ThematicBreak);
            }
        }
    }

    flush_pending(&mut blocks, &mut pending);
    blocks
}

/// Parses inline events until `stop` is reached (or input ends).
fn parse_inlines(events: &mut Parser<'_>, stop: Stop) -> Vec<Inline> {
    let mut inlines = Vec::new();

    while let Some(event) = events.next() {
        match event {
            Event::End(end) => {
                if end_matches(stop, &end) {
                    break;
                }
            }
            Event::Start(tag) => {
                if let Some(inline) = parse_inline_start(events, tag) {
                    push_inline(&mut inlines, inline);
                }
            }
            Event::Text(text) => {
                push_inline(&mut inlines, Inline::Text(text.into_string()));
            }
            Event::Code(text) => {
                push_inline(&mut inlines, Inline::Code(text.into_string()));
            }
            Event::InlineMath(text) | Event::DisplayMath(text) => {
                push_inline(&mut inlines, Inline::Text(text.into_string()));
            }
            Event::Html(text) | Event::InlineHtml(text) => {
                push_inline(&mut inlines, Inline::Text(text.into_string()));
            }
            Event::FootnoteReference(label) => {
                push_inline(&mut inlines, Inline::Text(format!("[^{label}]")));
            }
            Event::SoftBreak => {
                push_inline(&mut inlines, Inline::Text(" ".to_string()));
            }
            Event::HardBreak => {
                push_inline(&mut inlines, Inline::LineBreak);
            }
            Event::TaskListMarker(checked) => {
                let marker = if checked { "[x] " } else { "[ ] " };
                push_inline(&mut inlines, Inline::Text(marker.to_string()));
            }
            Event::Rule => {}
        }
    }

    inlines
}

/// Handles an inline `Start` tag that has already been consumed. Returns
/// `None` for tags that are not inline formatting.
fn parse_inline_start(events: &mut Parser<'_>, tag: Tag<'_>) -> Option<Inline> {
    match tag {
        Tag::Emphasis => {
            let children = parse_inlines(events, Stop::Emphasis);
            Some(Inline::Italic(children))
        }
        Tag::Strong => {
            let children = parse_inlines(events, Stop::Strong);
            Some(Inline::Bold(children))
        }
        Tag::Strikethrough => {
            let children = parse_inlines(events, Stop::Strikethrough);
            Some(Inline::Strikethrough(children))
        }
        Tag::Link { dest_url, .. } => {
            let text = parse_inlines(events, Stop::Link);
            Some(Inline::Link {
                text,
                url: dest_url.into_string(),
            })
        }
        Tag::Image { dest_url, .. } => {
            let alt_inlines = parse_inlines(events, Stop::Image);
            let alt = crate::document::plain_text(&alt_inlines);
            Some(Inline::Image {
                alt,
                src: dest_url.into_string(),
            })
        }
        _ => None,
    }
}

fn code_block_lang(kind: CodeBlockKind<'_>) -> Option<String> {
    match kind {
        CodeBlockKind::Indented => None,
        CodeBlockKind::Fenced(info) => {
            let first = info.split_whitespace().next();
            match first {
                Some(token) if !token.is_empty() => Some(token.to_string()),
                _ => None,
            }
        }
    }
}

fn collect_code_block(events: &mut Parser<'_>) -> String {
    let mut code = String::new();
    for event in events.by_ref() {
        match event {
            Event::Text(text) | Event::Code(text) => code.push_str(&text),
            Event::End(TagEnd::CodeBlock) => break,
            Event::SoftBreak => code.push('\n'),
            _ => {}
        }
    }
    strip_trailing_newline(&code)
}

fn collect_html_block(events: &mut Parser<'_>) -> String {
    let mut raw = String::new();
    for event in events.by_ref() {
        match event {
            Event::Html(text) | Event::InlineHtml(text) | Event::Text(text) => {
                raw.push_str(&text);
            }
            Event::End(TagEnd::HtmlBlock) => break,
            _ => {}
        }
    }
    raw
}

fn parse_list(events: &mut Parser<'_>, start: Option<u64>) -> Block {
    let ordered = start.is_some();
    let mut items = Vec::new();

    while let Some(event) = events.next() {
        match event {
            Event::Start(Tag::Item) => {
                let blocks = parse_blocks(events, Some(Stop::Item));
                items.push(blocks);
            }
            Event::Start(Tag::List(nested_start)) => {
                // Defensive handling for a list that is not wrapped in an item.
                let nested = parse_list(events, nested_start);
                items.push(vec![nested]);
            }
            Event::End(TagEnd::List(_)) => break,
            _ => {}
        }
    }

    Block::List {
        ordered,
        start,
        items,
    }
}

fn parse_table(events: &mut Parser<'_>) -> Block {
    let mut headers: Vec<Vec<Inline>> = Vec::new();
    let mut rows: Vec<Vec<Vec<Inline>>> = Vec::new();
    let mut in_head = false;
    let mut current_row: Option<Vec<Vec<Inline>>> = None;

    while let Some(event) = events.next() {
        match event {
            Event::End(TagEnd::Table) => break,
            Event::Start(Tag::TableHead) => {
                in_head = true;
                current_row = Some(Vec::new());
            }
            Event::End(TagEnd::TableHead) => {
                if let Some(row) = current_row.take() {
                    if headers.is_empty() {
                        headers = row;
                    } else if !row.is_empty() {
                        rows.push(row);
                    }
                }
                in_head = false;
            }
            Event::Start(Tag::TableRow) => {
                if !in_head {
                    current_row = Some(Vec::new());
                }
            }
            Event::End(TagEnd::TableRow) => {
                if !in_head && let Some(row) = current_row.take() {
                    rows.push(row);
                }
            }
            Event::Start(Tag::TableCell) => {
                let cell = parse_inlines(events, Stop::TableCell);
                if let Some(row) = current_row.as_mut() {
                    row.push(cell);
                }
            }
            _ => {}
        }
    }

    // GFM always emits a header, but keep the IR well-formed if events are
    // truncated: promote the first body row to the header row.
    if headers.is_empty() && !rows.is_empty() {
        headers = rows.remove(0);
    }

    Block::Table {
        headers,
        rows,
        header_spans: Vec::new(),
        row_spans: Vec::new(),
    }
}
