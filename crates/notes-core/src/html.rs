//! HTML parser producing the shared document IR.
//!
//! Uses `html5ever` with a reference-counted DOM (`markup5ever_rcdom`). The
//! parser is static and safe: scripts, styles, frames, templates, and document
//! head content are dropped, inline CSS is ignored, and unknown tags are
//! transparent (their children are processed in place).

use std::cell::RefCell;

use html5ever::tendril::TendrilSink;
use html5ever::{Attribute, ParseOpts, parse_document};
use markup5ever_rcdom::{Handle, NodeData, RcDom};

use crate::document::{Block, Document, Inline, push_inline, strip_trailing_newline};
use crate::error::Result;

/// Parses an HTML document into the shared document IR.
pub fn parse_html(input: &str) -> Result<Document> {
    let dom = parse_document(RcDom::default(), ParseOpts::default()).one(input);
    let blocks = collect_blocks(&dom.document);
    Ok(Document { blocks })
}

/// Inline collection state for one paragraph-like run.
///
/// Whitespace runs are collapsed across text node and element boundaries.
/// Spaces are emitted lazily at the stack depth where they occurred, so
/// leading/trailing whitespace and spaces around empty elements disappear
/// naturally.
struct InlineBuilder {
    stack: Vec<Vec<Inline>>,
    pending_space: Option<usize>,
    has_content: bool,
}

impl InlineBuilder {
    fn new() -> Self {
        Self {
            stack: vec![Vec::new()],
            pending_space: None,
            has_content: false,
        }
    }

    fn mark_content(&mut self) {
        self.has_content = true;
    }

    fn push_inline_current(&mut self, inline: Inline) {
        if let Some(current) = self.stack.last_mut() {
            push_inline(current, inline);
        }
    }

    fn emit_space_at(&mut self, depth: usize) {
        let target = depth.min(self.stack.len().saturating_sub(1));
        if let Some(current) = self.stack.get_mut(target) {
            push_inline(current, Inline::Text(" ".to_string()));
        }
    }

    fn flush_pending_space(&mut self) {
        if let Some(depth) = self.pending_space.take()
            && self.has_content
        {
            self.emit_space_at(depth);
        }
    }

    fn append_text(&mut self, raw: &str) {
        let mut buffer = String::new();
        for ch in raw.chars() {
            if is_html_whitespace(ch) {
                if !buffer.is_empty() {
                    let text = std::mem::take(&mut buffer);
                    self.push_inline_current(Inline::Text(text));
                    self.mark_content();
                }
                if self.has_content {
                    self.pending_space = Some(self.stack.len().saturating_sub(1));
                }
            } else {
                if let Some(depth) = self.pending_space.take()
                    && self.has_content
                {
                    self.emit_space_at(depth);
                }
                buffer.push(ch);
            }
        }
        if !buffer.is_empty() {
            self.push_inline_current(Inline::Text(buffer));
            self.mark_content();
        }
    }

    fn begin_wrapper(&mut self) {
        self.stack.push(Vec::new());
    }

    fn end_wrapper(&mut self) -> Vec<Inline> {
        if self.stack.len() <= 1 {
            return Vec::new();
        }
        let Some(children) = self.stack.pop() else {
            return Vec::new();
        };
        let parent_depth = self.stack.len().saturating_sub(1);
        if let Some(depth) = self.pending_space
            && depth > parent_depth
        {
            self.pending_space = Some(parent_depth);
        }
        children
    }

    /// Pushes an inline node without flushing pending whitespace first. Used
    /// for wrappers whose children may have left a trailing pending space.
    fn push_wrapper(&mut self, inline: Inline) {
        self.push_inline_current(inline);
        self.mark_content();
    }

    /// Pushes an atomic inline (code/image), flushing pending whitespace
    /// before it.
    fn push_atomic(&mut self, inline: Inline) {
        self.flush_pending_space();
        self.push_inline_current(inline);
        self.mark_content();
    }

    fn push_line_break(&mut self) {
        self.pending_space = None;
        self.push_inline_current(Inline::LineBreak);
        self.has_content = false;
    }

    fn finish(&mut self) -> Vec<Inline> {
        self.pending_space = None;
        let root = match self.stack.first_mut() {
            Some(root) => std::mem::take(root),
            None => Vec::new(),
        };
        self.stack.clear();
        self.has_content = false;
        root
    }
}

/// Block collection state. Inline runs are grouped into paragraphs and
/// flushed whenever a block-level element is encountered.
struct BlockBuilder {
    blocks: Vec<Block>,
    inline: InlineBuilder,
}

impl BlockBuilder {
    fn new() -> Self {
        Self {
            blocks: Vec::new(),
            inline: InlineBuilder::new(),
        }
    }

    fn flush_paragraph(&mut self) {
        let inlines = self.inline.finish();
        self.inline = InlineBuilder::new();
        if !inlines.is_empty() {
            self.blocks.push(Block::Paragraph(inlines));
        }
    }

    fn finish(mut self) -> Vec<Block> {
        self.flush_paragraph();
        self.blocks
    }
}

fn collect_blocks(node: &Handle) -> Vec<Block> {
    let mut builder = BlockBuilder::new();
    walk_block_children(&mut builder, node);
    builder.finish()
}

fn walk_block_children(builder: &mut BlockBuilder, node: &Handle) {
    for child in node.children.borrow().iter() {
        walk_block_node(builder, child);
    }
}

fn walk_block_node(builder: &mut BlockBuilder, node: &Handle) {
    match &node.data {
        NodeData::Text { contents } => {
            let text = contents.borrow();
            builder.inline.append_text(&text);
        }
        NodeData::Element { name, .. } => {
            let tag: &str = &name.local;
            if is_dropped(tag) {
                return;
            }
            if let Some(level) = heading_level(tag) {
                builder.flush_paragraph();
                let inlines = collect_inlines(node);
                builder.blocks.push(Block::Heading { level, inlines });
                return;
            }
            match tag {
                "p" => {
                    builder.flush_paragraph();
                    let inlines = collect_inlines(node);
                    if !inlines.is_empty() {
                        builder.blocks.push(Block::Paragraph(inlines));
                    }
                }
                "pre" => {
                    builder.flush_paragraph();
                    let code = strip_trailing_newline(&raw_text(node));
                    let lang = find_code_lang(node);
                    builder.blocks.push(Block::CodeBlock { lang, code });
                }
                "ul" => {
                    builder.flush_paragraph();
                    builder.blocks.push(convert_list(node, false));
                }
                "ol" => {
                    builder.flush_paragraph();
                    builder.blocks.push(convert_list(node, true));
                }
                "blockquote" => {
                    builder.flush_paragraph();
                    let inner = collect_blocks(node);
                    builder.blocks.push(Block::BlockQuote(inner));
                }
                "table" => {
                    builder.flush_paragraph();
                    builder.blocks.push(convert_table(node));
                }
                "hr" => {
                    builder.flush_paragraph();
                    builder.blocks.push(Block::ThematicBreak);
                }
                "strong" | "b" | "em" | "i" | "s" | "del" | "strike" | "code" | "a" | "img"
                | "br" => {
                    walk_inline_into(&mut builder.inline, node);
                }
                _ => walk_block_children(builder, node),
            }
        }
        _ => {}
    }
}

fn collect_inlines(node: &Handle) -> Vec<Inline> {
    let mut builder = InlineBuilder::new();
    walk_inline_children(&mut builder, node);
    builder.finish()
}

fn walk_inline_children(inline: &mut InlineBuilder, node: &Handle) {
    for child in node.children.borrow().iter() {
        walk_inline_into(inline, child);
    }
}

fn walk_inline_into(inline: &mut InlineBuilder, node: &Handle) {
    match &node.data {
        NodeData::Text { contents } => {
            let text = contents.borrow();
            inline.append_text(&text);
        }
        NodeData::Element { name, attrs, .. } => {
            let tag: &str = &name.local;
            if is_dropped(tag) {
                return;
            }
            match tag {
                "strong" | "b" => wrap_inline(inline, node, Inline::Bold),
                "em" | "i" => wrap_inline(inline, node, Inline::Italic),
                "s" | "del" | "strike" => wrap_inline(inline, node, Inline::Strikethrough),
                "a" => {
                    if let Some(url) = attr_from_attrs(attrs, "href") {
                        inline.begin_wrapper();
                        walk_inline_children(inline, node);
                        let text = inline.end_wrapper();
                        if !text.is_empty() {
                            inline.push_wrapper(Inline::Link { text, url });
                        }
                    } else {
                        walk_inline_children(inline, node);
                    }
                }
                "code" => {
                    let code = collapse_whitespace(&raw_text(node));
                    inline.push_atomic(Inline::Code(code));
                }
                "img" => {
                    let alt = attr_from_attrs(attrs, "alt");
                    if let Some(src) = attr_from_attrs(attrs, "src") {
                        let alt = alt.unwrap_or_default();
                        inline.push_atomic(Inline::Image { alt, src });
                    } else if let Some(alt) = alt
                        && !alt.is_empty()
                    {
                        inline.append_text(&alt);
                    }
                }
                "br" => inline.push_line_break(),
                _ => walk_inline_children(inline, node),
            }
        }
        _ => {}
    }
}

fn wrap_inline<F>(inline: &mut InlineBuilder, node: &Handle, wrap: F)
where
    F: FnOnce(Vec<Inline>) -> Inline,
{
    inline.begin_wrapper();
    walk_inline_children(inline, node);
    let children = inline.end_wrapper();
    if !children.is_empty() {
        inline.push_wrapper(wrap(children));
    }
}

fn convert_list(node: &Handle, ordered: bool) -> Block {
    let start = if ordered {
        match element_attr(node, "start").and_then(|value| value.trim().parse::<u64>().ok()) {
            Some(value) => Some(value),
            None => Some(1),
        }
    } else {
        None
    };

    let mut items = Vec::new();
    for child in node.children.borrow().iter() {
        if let NodeData::Element { name, .. } = &child.data {
            let tag: &str = &name.local;
            if tag == "li" {
                items.push(collect_blocks(child));
            }
        }
    }

    Block::List {
        ordered,
        start,
        items,
    }
}

type TableRow = Vec<(bool, Vec<Inline>)>;

fn convert_table(node: &Handle) -> Block {
    let mut head_rows: Vec<TableRow> = Vec::new();
    let mut body_rows: Vec<TableRow> = Vec::new();
    collect_table_rows(node, false, &mut head_rows, &mut body_rows);

    let mut headers: Vec<Vec<Inline>> = Vec::new();
    let mut rows: Vec<Vec<Vec<Inline>>> = Vec::new();

    for (index, row) in head_rows.into_iter().enumerate() {
        let cells: Vec<Vec<Inline>> = row.into_iter().map(|(_, inlines)| inlines).collect();
        if index == 0 {
            headers = cells;
        } else if !cells.is_empty() {
            rows.push(cells);
        }
    }

    if headers.is_empty() && !body_rows.is_empty() {
        let first = body_rows.remove(0);
        headers = first.into_iter().map(|(_, inlines)| inlines).collect();
    }

    for row in body_rows {
        rows.push(row.into_iter().map(|(_, inlines)| inlines).collect());
    }

    Block::Table {
        headers,
        rows,
        header_spans: Vec::new(),
        row_spans: Vec::new(),
    }
}

fn collect_table_rows(
    node: &Handle,
    in_head: bool,
    head_rows: &mut Vec<TableRow>,
    body_rows: &mut Vec<TableRow>,
) {
    for child in node.children.borrow().iter() {
        if let NodeData::Element { name, .. } = &child.data {
            let tag: &str = &name.local;
            if is_dropped(tag) {
                continue;
            }
            match tag {
                "thead" => collect_table_rows(child, true, head_rows, body_rows),
                "tbody" | "tfoot" => collect_table_rows(child, false, head_rows, body_rows),
                "tr" => {
                    let row = collect_table_cells(child);
                    if in_head {
                        head_rows.push(row);
                    } else {
                        body_rows.push(row);
                    }
                }
                "caption" | "colgroup" | "col" => {}
                _ => collect_table_rows(child, in_head, head_rows, body_rows),
            }
        }
    }
}

fn collect_table_cells(tr: &Handle) -> TableRow {
    let mut cells = Vec::new();
    for child in tr.children.borrow().iter() {
        if let NodeData::Element { name, .. } = &child.data {
            let tag: &str = &name.local;
            if tag == "td" || tag == "th" {
                let inlines = collect_inlines(child);
                cells.push((tag == "th", inlines));
            }
        }
    }
    cells
}

fn heading_level(tag: &str) -> Option<u8> {
    match tag {
        "h1" => Some(1),
        "h2" => Some(2),
        "h3" => Some(3),
        "h4" => Some(4),
        "h5" => Some(5),
        "h6" => Some(6),
        _ => None,
    }
}

fn is_dropped(tag: &str) -> bool {
    matches!(
        tag,
        "script"
            | "style"
            | "noscript"
            | "iframe"
            | "template"
            | "head"
            | "title"
            | "meta"
            | "link"
            | "base"
    )
}

fn is_html_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\t' | '\n' | '\r' | '\u{0C}')
}

fn attr_from_attrs(attrs: &RefCell<Vec<Attribute>>, name: &str) -> Option<String> {
    let borrowed = attrs.borrow();
    for attr in borrowed.iter() {
        let local: &str = &attr.name.local;
        if local == name {
            return Some(attr.value.to_string());
        }
    }
    None
}

fn element_attr(node: &Handle, name: &str) -> Option<String> {
    match &node.data {
        NodeData::Element { attrs, .. } => attr_from_attrs(attrs, name),
        _ => None,
    }
}

fn collapse_whitespace(input: &str) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    for ch in input.chars() {
        if is_html_whitespace(ch) {
            if !out.is_empty() {
                pending_space = true;
            }
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.push(ch);
        }
    }
    out
}

fn raw_text(node: &Handle) -> String {
    let mut out = String::new();
    collect_raw_text(node, &mut out);
    out
}

fn collect_raw_text(node: &Handle, out: &mut String) {
    match &node.data {
        NodeData::Text { contents } => out.push_str(&contents.borrow()),
        NodeData::Element { name, .. } => {
            let tag: &str = &name.local;
            if is_dropped(tag) {
                return;
            }
            for child in node.children.borrow().iter() {
                collect_raw_text(child, out);
            }
        }
        _ => {}
    }
}

fn find_code_lang(node: &Handle) -> Option<String> {
    if let NodeData::Element { name, attrs, .. } = &node.data {
        let tag: &str = &name.local;
        if is_dropped(tag) {
            return None;
        }
        if tag == "code"
            && let Some(class) = attr_from_attrs(attrs, "class")
        {
            for token in class.split_whitespace() {
                if let Some(lang) = token.strip_prefix("language-")
                    && !lang.is_empty()
                {
                    return Some(lang.to_string());
                }
            }
        }
        for child in node.children.borrow().iter() {
            if let Some(lang) = find_code_lang(child) {
                return Some(lang);
            }
        }
    }
    None
}
