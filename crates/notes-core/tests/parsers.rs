use notes_core::{Block, Document, Inline, parse_html, parse_markdown};

fn t(text: &str) -> Inline {
    Inline::Text(text.to_string())
}

fn p(inlines: Vec<Inline>) -> Block {
    Block::Paragraph(inlines)
}

fn link(text: Vec<Inline>, url: &str) -> Inline {
    Inline::Link {
        text,
        url: url.to_string(),
    }
}

fn image(alt: &str, src: &str) -> Inline {
    Inline::Image {
        alt: alt.to_string(),
        src: src.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Markdown
// ---------------------------------------------------------------------------

#[test]
fn markdown_empty_and_whitespace_input() {
    assert_eq!(parse_markdown("").unwrap(), Document::default());
    assert_eq!(parse_markdown("  \n\t\n").unwrap(), Document::default());
}

#[test]
fn markdown_headings_h1_to_h6() {
    let doc =
        parse_markdown("# One\n\n## Two\n\n### Three\n\n#### Four\n\n##### Five\n\n###### Six\n")
            .unwrap();
    let expected = Document {
        blocks: vec![
            Block::Heading {
                level: 1,
                inlines: vec![t("One")],
            },
            Block::Heading {
                level: 2,
                inlines: vec![t("Two")],
            },
            Block::Heading {
                level: 3,
                inlines: vec![t("Three")],
            },
            Block::Heading {
                level: 4,
                inlines: vec![t("Four")],
            },
            Block::Heading {
                level: 5,
                inlines: vec![t("Five")],
            },
            Block::Heading {
                level: 6,
                inlines: vec![t("Six")],
            },
        ],
    };
    assert_eq!(doc, expected);
}

#[test]
fn markdown_paragraph_inline_formatting() {
    let doc = parse_markdown(
        "Hello **bold** and *italic* and ~~strike~~ and `code` and [link](https://example.com) and ![alt](img.png).",
    )
    .unwrap();
    let expected = Document {
        blocks: vec![p(vec![
            t("Hello "),
            Inline::Bold(vec![t("bold")]),
            t(" and "),
            Inline::Italic(vec![t("italic")]),
            t(" and "),
            Inline::Strikethrough(vec![t("strike")]),
            t(" and "),
            Inline::Code("code".to_string()),
            t(" and "),
            link(vec![t("link")], "https://example.com"),
            t(" and "),
            image("alt", "img.png"),
            t("."),
        ])],
    };
    assert_eq!(doc, expected);
}

#[test]
fn markdown_link_with_formatted_text() {
    let doc = parse_markdown("[**bold** link](https://example.com)").unwrap();
    let expected = Document {
        blocks: vec![p(vec![link(
            vec![Inline::Bold(vec![t("bold")]), t(" link")],
            "https://example.com",
        )])],
    };
    assert_eq!(doc, expected);
}

#[test]
fn markdown_nested_lists_and_ordered_start() {
    let doc =
        parse_markdown("- one\n  - nested a\n  - nested b\n- two\n\n3. three\n4. four\n").unwrap();
    let expected = Document {
        blocks: vec![
            Block::List {
                ordered: false,
                start: None,
                items: vec![
                    vec![
                        p(vec![t("one")]),
                        Block::List {
                            ordered: false,
                            start: None,
                            items: vec![vec![p(vec![t("nested a")])], vec![p(vec![t("nested b")])]],
                        },
                    ],
                    vec![p(vec![t("two")])],
                ],
            },
            Block::List {
                ordered: true,
                start: Some(3),
                items: vec![vec![p(vec![t("three")])], vec![p(vec![t("four")])]],
            },
        ],
    };
    assert_eq!(doc, expected);
}

#[test]
fn markdown_task_lists() {
    let doc = parse_markdown("- [x] done\n- [ ] todo\n").unwrap();
    let expected = Document {
        blocks: vec![Block::List {
            ordered: false,
            start: None,
            items: vec![vec![p(vec![t("[x] done")])], vec![p(vec![t("[ ] todo")])]],
        }],
    };
    assert_eq!(doc, expected);
}

#[test]
fn markdown_fenced_and_indented_code_blocks() {
    let doc = parse_markdown(
        "```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n\n```\nplain\n```\n\n    indented\n    code\n",
    )
    .unwrap();
    let expected = Document {
        blocks: vec![
            Block::CodeBlock {
                lang: Some("rust".to_string()),
                code: "fn main() {\n    println!(\"hi\");\n}".to_string(),
            },
            Block::CodeBlock {
                lang: None,
                code: "plain".to_string(),
            },
            Block::CodeBlock {
                lang: None,
                code: "indented\ncode".to_string(),
            },
        ],
    };
    assert_eq!(doc, expected);
}

#[test]
fn markdown_blockquote_nested() {
    let doc = parse_markdown("> quoted text\n>\n> - item\n>\n> > inner\n").unwrap();
    let expected = Document {
        blocks: vec![Block::BlockQuote(vec![
            p(vec![t("quoted text")]),
            Block::List {
                ordered: false,
                start: None,
                items: vec![vec![p(vec![t("item")])]],
            },
            Block::BlockQuote(vec![p(vec![t("inner")])]),
        ])],
    };
    assert_eq!(doc, expected);
}

#[test]
fn markdown_table_with_inline_cells() {
    let doc =
        parse_markdown("| Name | Value |\n| --- | :---: |\n| **a** | `1` |\n| b | 2 |\n").unwrap();
    let expected = Document {
        blocks: vec![Block::Table {
            headers: vec![vec![t("Name")], vec![t("Value")]],
            rows: vec![
                vec![
                    vec![Inline::Bold(vec![t("a")])],
                    vec![Inline::Code("1".to_string())],
                ],
                vec![vec![t("b")], vec![t("2")]],
            ],
            header_spans: Vec::new(),
            row_spans: Vec::new(),
        }],
    };
    assert_eq!(doc, expected);
}

#[test]
fn markdown_thematic_break() {
    let doc = parse_markdown("before\n\n---\n\nafter\n").unwrap();
    let expected = Document {
        blocks: vec![
            p(vec![t("before")]),
            Block::ThematicBreak,
            p(vec![t("after")]),
        ],
    };
    assert_eq!(doc, expected);
}

#[test]
fn markdown_soft_and_hard_breaks() {
    let doc = parse_markdown("soft\nbreak\n\nhard  \nbreak").unwrap();
    let expected = Document {
        blocks: vec![
            p(vec![t("soft break")]),
            p(vec![t("hard"), Inline::LineBreak, t("break")]),
        ],
    };
    assert_eq!(doc, expected);
}

#[test]
fn markdown_html_is_treated_as_plain_text() {
    let inline = parse_markdown("before <span>html</span> after").unwrap();
    let expected_inline = Document {
        blocks: vec![p(vec![t("before <span>html</span> after")])],
    };
    assert_eq!(inline, expected_inline);

    let block = parse_markdown("<div>\nraw block\n</div>\n").unwrap();
    let expected_block = Document {
        blocks: vec![p(vec![t("<div>\nraw block\n</div>")])],
    };
    assert_eq!(block, expected_block);
}

#[test]
fn markdown_malformed_input_does_not_panic() {
    let doc =
        parse_markdown("# heading\n\n> quote *unclosed\n\n```rust\nunclosed code\n\n[bad](<url")
            .unwrap();
    assert!(!doc.blocks.is_empty());

    let unclosed_tag = parse_markdown("hello <b>world").unwrap();
    let expected = Document {
        blocks: vec![p(vec![t("hello <b>world")])],
    };
    assert_eq!(unclosed_tag, expected);
}

// ---------------------------------------------------------------------------
// HTML
// ---------------------------------------------------------------------------

#[test]
fn html_empty_input() {
    assert_eq!(parse_html("").unwrap(), Document::default());
    assert_eq!(
        parse_html("<html><body>   \n  </body></html>").unwrap(),
        Document::default()
    );
}

#[test]
fn html_headings_and_paragraphs() {
    let doc = parse_html("<h1>Title</h1><h3>Sub</h3><p>Hello world</p>").unwrap();
    let expected = Document {
        blocks: vec![
            Block::Heading {
                level: 1,
                inlines: vec![t("Title")],
            },
            Block::Heading {
                level: 3,
                inlines: vec![t("Sub")],
            },
            p(vec![t("Hello world")]),
        ],
    };
    assert_eq!(doc, expected);
}

#[test]
fn html_inline_formatting_link_and_image() {
    let doc = parse_html(
        "<p>Hello <strong>bold</strong> and <em>italic</em> and <s>strike</s> and <code>code</code> and <a href=\"https://example.com\">link</a> and <img src=\"img.png\" alt=\"alt\">.</p>",
    )
    .unwrap();
    let expected = Document {
        blocks: vec![p(vec![
            t("Hello "),
            Inline::Bold(vec![t("bold")]),
            t(" and "),
            Inline::Italic(vec![t("italic")]),
            t(" and "),
            Inline::Strikethrough(vec![t("strike")]),
            t(" and "),
            Inline::Code("code".to_string()),
            t(" and "),
            link(vec![t("link")], "https://example.com"),
            t(" and "),
            image("alt", "img.png"),
            t("."),
        ])],
    };
    assert_eq!(doc, expected);
}

#[test]
fn html_alias_inline_tags() {
    let doc = parse_html("<p><b>b</b> <i>i</i> <del>d</del> <strike>s</strike></p>").unwrap();
    let expected = Document {
        blocks: vec![p(vec![
            Inline::Bold(vec![t("b")]),
            t(" "),
            Inline::Italic(vec![t("i")]),
            t(" "),
            Inline::Strikethrough(vec![t("d")]),
            t(" "),
            Inline::Strikethrough(vec![t("s")]),
        ])],
    };
    assert_eq!(doc, expected);
}

#[test]
fn html_nested_lists_and_ordered_start() {
    let doc = parse_html(
        "<ul><li>one<ul><li>nested</li></ul></li><li>two</li></ul><ol start=\"3\"><li>three</li><li>four</li></ol>",
    )
    .unwrap();
    let expected = Document {
        blocks: vec![
            Block::List {
                ordered: false,
                start: None,
                items: vec![
                    vec![
                        p(vec![t("one")]),
                        Block::List {
                            ordered: false,
                            start: None,
                            items: vec![vec![p(vec![t("nested")])]],
                        },
                    ],
                    vec![p(vec![t("two")])],
                ],
            },
            Block::List {
                ordered: true,
                start: Some(3),
                items: vec![vec![p(vec![t("three")])], vec![p(vec![t("four")])]],
            },
        ],
    };
    assert_eq!(doc, expected);
}

#[test]
fn html_ordered_list_defaults_to_start_one() {
    let doc = parse_html("<ol><li>first</li></ol>").unwrap();
    let expected = Document {
        blocks: vec![Block::List {
            ordered: true,
            start: Some(1),
            items: vec![vec![p(vec![t("first")])]],
        }],
    };
    assert_eq!(doc, expected);
}

#[test]
fn html_blockquote() {
    let doc = parse_html("<blockquote><p>quoted</p><ul><li>item</li></ul></blockquote>").unwrap();
    let expected = Document {
        blocks: vec![Block::BlockQuote(vec![
            p(vec![t("quoted")]),
            Block::List {
                ordered: false,
                start: None,
                items: vec![vec![p(vec![t("item")])]],
            },
        ])],
    };
    assert_eq!(doc, expected);
}

#[test]
fn html_pre_code_block_with_language() {
    let doc = parse_html("<pre><code class=\"language-rust\">fn main() {}\n</code></pre>").unwrap();
    let expected = Document {
        blocks: vec![Block::CodeBlock {
            lang: Some("rust".to_string()),
            code: "fn main() {}".to_string(),
        }],
    };
    assert_eq!(doc, expected);
}

#[test]
fn html_pre_preserves_whitespace_and_multiple_classes() {
    let doc = parse_html(
        "<pre><code class=\"hljs language-text extra\">  line 1\n    line 2\n</code></pre>",
    )
    .unwrap();
    let expected = Document {
        blocks: vec![Block::CodeBlock {
            lang: Some("text".to_string()),
            code: "  line 1\n    line 2".to_string(),
        }],
    };
    assert_eq!(doc, expected);
}

#[test]
fn html_inline_code_collapses_whitespace() {
    let doc = parse_html("<p>Use <code>foo   bar</code>.</p>").unwrap();
    let expected = Document {
        blocks: vec![p(vec![
            t("Use "),
            Inline::Code("foo bar".to_string()),
            t("."),
        ])],
    };
    assert_eq!(doc, expected);
}

#[test]
fn html_table_thead_and_tbody() {
    let doc = parse_html(
        "<table><thead><tr><th>Name</th><th>Value</th></tr></thead><tbody><tr><td><strong>a</strong></td><td>1</td></tr><tr><td>b</td><td>2</td></tr></tbody></table>",
    )
    .unwrap();
    let expected = Document {
        blocks: vec![Block::Table {
            headers: vec![vec![t("Name")], vec![t("Value")]],
            rows: vec![
                vec![vec![Inline::Bold(vec![t("a")])], vec![t("1")]],
                vec![vec![t("b")], vec![t("2")]],
            ],
            header_spans: Vec::new(),
            row_spans: Vec::new(),
        }],
    };
    assert_eq!(doc, expected);
}

#[test]
fn html_table_first_row_becomes_header_without_thead() {
    let doc =
        parse_html("<table><tr><th>H1</th><th>H2</th></tr><tr><td>a</td><td>b</td></tr></table>")
            .unwrap();
    let expected = Document {
        blocks: vec![Block::Table {
            headers: vec![vec![t("H1")], vec![t("H2")]],
            rows: vec![vec![vec![t("a")], vec![t("b")]]],
            header_spans: Vec::new(),
            row_spans: Vec::new(),
        }],
    };
    assert_eq!(doc, expected);
}

#[test]
fn html_links_images_breaks_and_thematic_break() {
    let doc = parse_html(
        "<p>a<br>b</p><hr><p><a href=\"/local\">link</a></p><p><img src=\"p.png\" alt=\"pic\"></p>",
    )
    .unwrap();
    let expected = Document {
        blocks: vec![
            p(vec![t("a"), Inline::LineBreak, t("b")]),
            Block::ThematicBreak,
            p(vec![link(vec![t("link")], "/local")]),
            p(vec![image("pic", "p.png")]),
        ],
    };
    assert_eq!(doc, expected);
}

#[test]
fn html_drops_script_style_and_unsafe_content() {
    let doc = parse_html(
        "<html><head><title>Title</title><style>body{}</style></head><body><script>alert(1)</script><style>.x{}</style><noscript>no</noscript><iframe src=\"x\">frame text</iframe><template><p>tpl</p></template><p>visible</p></body></html>",
    )
    .unwrap();
    let expected = Document {
        blocks: vec![p(vec![t("visible")])],
    };
    assert_eq!(doc, expected);
}

#[test]
fn html_unknown_tags_are_transparent() {
    let doc = parse_html(
        "<div><p>Hello <span class=\"x\">big <custom-tag>world</custom-tag></span></p></div>",
    )
    .unwrap();
    let expected = Document {
        blocks: vec![p(vec![t("Hello big world")])],
    };
    assert_eq!(doc, expected);
}

#[test]
fn html_whitespace_collapses_and_trims() {
    let doc = parse_html("<p>  Hello \n\t  world   again  </p>").unwrap();
    let expected = Document {
        blocks: vec![p(vec![t("Hello world again")])],
    };
    assert_eq!(doc, expected);

    let cross_element = parse_html("<p>a <span>b</span> c</p>").unwrap();
    assert_eq!(
        cross_element,
        Document {
            blocks: vec![p(vec![t("a b c")])],
        }
    );
}

#[test]
fn html_malformed_unclosed_tags_do_not_panic() {
    let doc = parse_html("<div><p>hello <b>world").unwrap();
    let expected = Document {
        blocks: vec![p(vec![t("hello "), Inline::Bold(vec![t("world")])])],
    };
    assert_eq!(doc, expected);

    let paragraphs = parse_html("<p>before<p>after").unwrap();
    assert_eq!(
        paragraphs,
        Document {
            blocks: vec![p(vec![t("before")]), p(vec![t("after")])],
        }
    );
}
