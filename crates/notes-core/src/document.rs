//! Shared document intermediate representation (IR).
//!
//! Both the Markdown and HTML parsers produce this IR so that a single preview
//! renderer can display every supported format consistently.

/// Root document node containing top-level blocks.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Document {
    pub blocks: Vec<Block>,
}

impl Document {
    /// Creates a document from top-level blocks.
    pub fn new(blocks: Vec<Block>) -> Self {
        Self { blocks }
    }

    /// Returns `true` if the document contains no blocks.
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty()
    }
}

/// A block-level element in the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Heading {
        level: u8,
        inlines: Vec<Inline>,
    },
    Paragraph(Vec<Inline>),
    CodeBlock {
        lang: Option<String>,
        code: String,
    },
    List {
        ordered: bool,
        start: Option<u64>,
        items: Vec<Vec<Block>>,
    },
    BlockQuote(Vec<Block>),
    Table {
        headers: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
        /// Horizontal spans aligned with `headers`; empty means every cell spans 1 column.
        header_spans: Vec<u16>,
        /// Horizontal spans for each row in `rows`; empty or missing entries mean span 1.
        row_spans: Vec<Vec<u16>>,
    },
    Image {
        alt: String,
        src: String,
    },
    ThematicBreak,
}

/// An inline-level element in the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Inline {
    Text(String),
    Bold(Vec<Inline>),
    Italic(Vec<Inline>),
    Strikethrough(Vec<Inline>),
    Code(String),
    Link { text: Vec<Inline>, url: String },
    Image { alt: String, src: String },
    LineBreak,
}

/// Appends an inline, merging adjacent text runs and dropping empty text.
pub(crate) fn push_inline(out: &mut Vec<Inline>, inline: Inline) {
    match inline {
        Inline::Text(text) => {
            if text.is_empty() {
                return;
            }
            if let Some(Inline::Text(previous)) = out.last_mut() {
                previous.push_str(&text);
            } else {
                out.push(Inline::Text(text));
            }
        }
        other => out.push(other),
    }
}

/// Flattens inline content to its plain text form (used for image alt text).
pub(crate) fn plain_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for inline in inlines {
        append_plain_text(inline, &mut out);
    }
    out
}

fn append_plain_text(inline: &Inline, out: &mut String) {
    match inline {
        Inline::Text(text) | Inline::Code(text) => out.push_str(text),
        Inline::Bold(children) | Inline::Italic(children) | Inline::Strikethrough(children) => {
            for child in children {
                append_plain_text(child, out);
            }
        }
        Inline::Link { text, .. } => {
            for child in text {
                append_plain_text(child, out);
            }
        }
        Inline::Image { alt, .. } => out.push_str(alt),
        Inline::LineBreak => out.push(' '),
    }
}

/// Removes a single trailing line ending from verbatim block text.
pub(crate) fn strip_trailing_newline(text: &str) -> String {
    let stripped = match text.strip_suffix("\r\n") {
        Some(rest) => rest,
        None => match text.strip_suffix('\n') {
            Some(rest) => rest,
            None => text,
        },
    };
    stripped.to_string()
}
