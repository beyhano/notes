use std::io::{Cursor, Write};
use std::sync::Arc;

use craft_pptx::text::Strike as PptxStrike;
use craft_pptx::{
    Paragraph as PptxParagraph, PhType, Placeholder, Plain as PptxPlain, Presentation, Run,
    RunProps, Shape, ShapeId, ShapeKind, Slide, SlideId, Table as PptxTable, TextBody,
};
use craft_wordmodel::props::{NumRef, RowProps, TextFrame};
use craft_wordmodel::{
    Block as WordBlock, Cell, CharProps, Document as WordDocument, ListKind, Paragraph, Row, Table,
    para_block,
};
use gridcraft_core::region::{DateOrder, Grouping};
use notes_core::{
    Block, CoreError, Inline, TR_TR, parse_docx, parse_pptx, parse_xlsx, parse_xlsx_with_region,
    xlsx_region_for_language,
};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

fn make_zip(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let options = SimpleFileOptions::default();
        for (name, content) in entries {
            writer.start_file(*name, options).unwrap();
            writer.write_all(content.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
    }
    cursor.into_inner()
}

fn text(value: &str) -> Inline {
    Inline::Text(value.to_string())
}

#[test]
fn docx_parses_headings_runs_lists_and_tables() {
    let document_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"
            xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <w:body>
    <w:p>
      <w:pPr><w:pStyle w:val="Heading1"/></w:pPr>
      <w:r><w:t>Intro</w:t></w:r>
    </w:p>
    <w:p>
      <w:r><w:rPr><w:b/></w:rPr><w:t>Bold</w:t></w:r>
      <w:r><w:t xml:space="preserve"> plain</w:t></w:r>
      <w:r><w:rPr><w:i/></w:rPr><w:t> italic</w:t></w:r>
      <w:r><w:rPr><w:strike/></w:rPr><w:t> strike</w:t></w:r>
      <w:hyperlink r:id="rId1"><w:r><w:t> link</w:t></w:r></w:hyperlink>
      <w:r><w:instrText>PAGE</w:instrText></w:r>
      <w:r><w:tab/><w:t>tab</w:t><w:br/><w:t>after</w:t></w:r>
    </w:p>
    <w:p>
      <w:pPr><w:pStyle w:val="ListBullet"/><w:numPr><w:ilvl w:val="0"/></w:numPr></w:pPr>
      <w:r><w:t>One</w:t></w:r>
    </w:p>
    <w:p>
      <w:pPr><w:pStyle w:val="ListBullet"/><w:numPr/></w:pPr>
      <w:r><w:t>Two</w:t></w:r>
    </w:p>
    <w:p>
      <w:pPr><w:pStyle w:val="ListNumber"/><w:numPr/></w:pPr>
      <w:r><w:t>First</w:t></w:r>
    </w:p>
    <w:p>
      <w:pPr><w:pStyle w:val="ListNumber"/><w:numPr/></w:pPr>
      <w:r><w:t>Second</w:t></w:r>
    </w:p>
    <w:p/>
    <w:tbl>
      <w:tr>
        <w:trPr><w:tblHeader/></w:trPr>
        <w:tc><w:p><w:r><w:t>H1</w:t></w:r></w:p></w:tc>
        <w:tc><w:p><w:r><w:t>H2</w:t></w:r></w:p></w:tc>
      </w:tr>
      <w:tr>
        <w:tc>
          <w:p><w:r><w:t>A</w:t></w:r></w:p>
          <w:p><w:r><w:t>A2</w:t></w:r></w:p>
        </w:tc>
        <w:tc/>
      </w:tr>
    </w:tbl>
    <w:sectPr/>
  </w:body>
</w:document>"#;
    let bytes = make_zip(&[("word/document.xml", document_xml)]);
    let document = parse_docx(&bytes).unwrap();
    assert_eq!(document.blocks.len(), 5);

    assert_eq!(
        document.blocks[0],
        Block::Heading {
            level: 1,
            inlines: vec![text("Intro")],
        }
    );
    assert_eq!(
        document.blocks[1],
        Block::Paragraph(vec![
            Inline::Bold(vec![text("Bold")]),
            text(" plain"),
            Inline::Italic(vec![text(" italic")]),
            Inline::Strikethrough(vec![text(" strike")]),
            text(" link tab"),
            Inline::LineBreak,
            text("after"),
        ])
    );
    assert_eq!(
        document.blocks[2],
        Block::List {
            ordered: false,
            start: None,
            items: vec![
                vec![Block::Paragraph(vec![text("One")])],
                vec![Block::Paragraph(vec![text("Two")])],
            ],
        }
    );
    assert_eq!(
        document.blocks[3],
        Block::List {
            ordered: true,
            start: None,
            items: vec![
                vec![Block::Paragraph(vec![text("First")])],
                vec![Block::Paragraph(vec![text("Second")])],
            ],
        }
    );
    assert_eq!(
        document.blocks[4],
        Block::Table {
            headers: vec![vec![text("H1")], vec![text("H2")]],
            rows: vec![vec![
                vec![text("A"), Inline::LineBreak, text("A2")],
                Vec::new(),
            ]],
            header_spans: vec![1, 1],
            row_spans: vec![vec![1, 1]],
        }
    );
}

#[test]
fn docx_craft_path_parses_rich_document_written_by_craft_docx() {
    let mut word_doc = WordDocument::new();
    word_doc.body.clear();

    word_doc.body.push(para_block(
        Paragraph::with_text("Heading One", CharProps::default()).styled("Heading1"),
    ));
    word_doc.body.push(para_block(
        Paragraph::with_text("Subheading", CharProps::default()).styled("Heading2"),
    ));

    let mut paragraph = Paragraph::new();
    paragraph.push_text(
        "Bold",
        &CharProps {
            bold: Some(true),
            ..Default::default()
        },
    );
    paragraph.push_text(" plain ", &CharProps::default());
    paragraph.push_text(
        "italic",
        &CharProps {
            italic: Some(true),
            ..Default::default()
        },
    );
    paragraph.push_text(
        " strike",
        &CharProps {
            strike: Some(true),
            ..Default::default()
        },
    );
    paragraph.push_text(
        " link",
        &CharProps {
            link: Some("https://example.com".to_string()),
            ..Default::default()
        },
    );
    word_doc.body.push(para_block(paragraph));

    let bullet = Arc::make_mut(&mut word_doc.numbering).add_list(ListKind::Bullet);
    let numbered = Arc::make_mut(&mut word_doc.numbering).add_list(ListKind::Numbered);
    for (label, num) in [("Bullet one", bullet), ("Bullet two", bullet)] {
        let mut item = Paragraph::with_text(label, CharProps::default()).styled("ListParagraph");
        item.props.numbering = Some(NumRef { num, level: 0 });
        word_doc.body.push(para_block(item));
    }
    for (label, num) in [("First", numbered), ("Second", numbered)] {
        let mut item = Paragraph::with_text(label, CharProps::default()).styled("ListParagraph");
        item.props.numbering = Some(NumRef { num, level: 0 });
        word_doc.body.push(para_block(item));
    }

    let table = Table {
        rows: vec![
            Row {
                props: RowProps {
                    header: true,
                    ..Default::default()
                },
                cells: vec![Cell::with_text("H1"), Cell::with_text("H2")],
                ..Default::default()
            },
            Row {
                cells: vec![Cell::with_text("A"), Cell::with_text("B")],
                ..Default::default()
            },
        ],
        ..Default::default()
    };
    word_doc.body.push(Arc::new(WordBlock::Table(table)));

    let bytes = craft_docx::write(&word_doc).expect("craft-docx write");
    assert!(
        craft_docx::read(&bytes).is_ok(),
        "fixture must use craft-docx path"
    );

    let document = parse_docx(&bytes).unwrap();
    assert_eq!(document.blocks.len(), 6);
    assert_eq!(
        document.blocks[0],
        Block::Heading {
            level: 1,
            inlines: vec![text("Heading One")],
        }
    );
    assert_eq!(
        document.blocks[1],
        Block::Heading {
            level: 2,
            inlines: vec![text("Subheading")],
        }
    );
    assert_eq!(
        document.blocks[2],
        Block::Paragraph(vec![
            Inline::Bold(vec![text("Bold")]),
            text(" plain "),
            Inline::Italic(vec![text("italic")]),
            Inline::Strikethrough(vec![text(" strike")]),
            Inline::Link {
                text: vec![text(" link")],
                url: "https://example.com".to_string(),
            },
        ])
    );
    assert_eq!(
        document.blocks[3],
        Block::List {
            ordered: false,
            start: None,
            items: vec![
                vec![Block::Paragraph(vec![text("Bullet one")])],
                vec![Block::Paragraph(vec![text("Bullet two")])],
            ],
        }
    );
    assert_eq!(
        document.blocks[4],
        Block::List {
            ordered: true,
            start: None,
            items: vec![
                vec![Block::Paragraph(vec![text("First")])],
                vec![Block::Paragraph(vec![text("Second")])],
            ],
        }
    );
    assert_eq!(
        document.blocks[5],
        Block::Table {
            headers: vec![vec![text("H1")], vec![text("H2")]],
            rows: vec![vec![vec![text("A")], vec![text("B")]]],
            header_spans: vec![1, 1],
            row_spans: vec![vec![1, 1]],
        }
    );
}

#[test]
fn docx_heading_style_name_and_outline_levels_resolve() {
    let document_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:p><w:pPr><w:pStyle w:val="NameOnly"/></w:pPr><w:r><w:t>By Name</w:t></w:r></w:p>
    <w:p><w:pPr><w:pStyle w:val="Outlined"/></w:pPr><w:r><w:t>By Style Outline</w:t></w:r></w:p>
    <w:p><w:pPr><w:outlineLvl w:val="1"/></w:pPr><w:r><w:t>By Direct Outline</w:t></w:r></w:p>
  </w:body>
</w:document>"#;
    let styles_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:style w:type="paragraph" w:styleId="NameOnly">
    <w:name w:val="Heading 2"/>
  </w:style>
  <w:style w:type="paragraph" w:styleId="Outlined">
    <w:name w:val="Custom Outlined"/>
    <w:pPr><w:outlineLvl w:val="2"/></w:pPr>
  </w:style>
</w:styles>"#;
    let bytes = make_zip(&[
        ("word/document.xml", document_xml),
        ("word/styles.xml", styles_xml),
    ]);
    assert!(
        craft_docx::read(&bytes).is_ok(),
        "fixture must use craft-docx path"
    );
    let document = parse_docx(&bytes).unwrap();
    assert_eq!(document.blocks.len(), 3);
    assert_eq!(
        document.blocks[0],
        Block::Heading {
            level: 2,
            inlines: vec![text("By Name")],
        }
    );
    assert_eq!(
        document.blocks[1],
        Block::Heading {
            level: 3,
            inlines: vec![text("By Style Outline")],
        }
    );
    assert_eq!(
        document.blocks[2],
        Block::Heading {
            level: 2,
            inlines: vec![text("By Direct Outline")],
        }
    );
}

#[test]
fn docx_nested_table_in_cell_is_flattened() {
    let document_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
  <w:body>
    <w:tbl>
      <w:tr>
        <w:tc>
          <w:p><w:r><w:t>Outer</w:t></w:r></w:p>
          <w:tbl>
            <w:tr><w:tc><w:p><w:r><w:t>Inner</w:t></w:r></w:p></w:tc></w:tr>
          </w:tbl>
          <w:p><w:r><w:t>After</w:t></w:r></w:p>
        </w:tc>
      </w:tr>
    </w:tbl>
  </w:body>
</w:document>"#;
    let bytes = make_zip(&[("word/document.xml", document_xml)]);
    assert!(
        craft_docx::read(&bytes).is_ok(),
        "fixture must use craft-docx path"
    );
    let document = parse_docx(&bytes).unwrap();
    assert_eq!(
        document.blocks,
        vec![Block::Table {
            headers: Vec::new(),
            rows: vec![vec![vec![
                text("Outer"),
                Inline::LineBreak,
                text("Inner"),
                Inline::LineBreak,
                text("After"),
            ]]],
            header_spans: Vec::new(),
            row_spans: vec![vec![1]],
        }]
    );
}

#[test]
fn docx_craft_path_preserves_spans_and_ignores_framed_heading_styles() {
    let mut word_doc = WordDocument::new();
    word_doc.body.clear();

    let mut table = Table::default();
    let mut title = Cell::with_text("Section Title");
    title.props.span = 3;
    table.rows.push(Row {
        cells: vec![title],
        ..Default::default()
    });
    let mut value = Cell::with_text("Value");
    value.props.span = 2;
    table.rows.push(Row {
        cells: vec![Cell::with_text("Label"), value],
        ..Default::default()
    });
    let mut trailing_empty = Cell::with_text("");
    trailing_empty.props.span = 3;
    table.rows.push(Row {
        cells: vec![trailing_empty],
        ..Default::default()
    });
    word_doc.body.push(Arc::new(WordBlock::Table(table)));

    let mut signature = Paragraph::with_text(
        "Н.М.Кирьянова",
        CharProps {
            italic: Some(true),
            ..Default::default()
        },
    );
    signature.props.style = Some("Heading1".to_string());
    signature.props.outline_level = Some(0);
    signature.props.frame = Some(TextFrame {
        h_anchor: "text".to_string(),
        v_anchor: "text".to_string(),
        wrap: "none".to_string(),
        ..Default::default()
    });
    word_doc.body.push(para_block(signature));

    let bytes = craft_docx::write(&word_doc).expect("craft-docx write");
    assert!(
        craft_docx::read(&bytes).is_ok(),
        "fixture must use craft-docx path"
    );
    let document = parse_docx(&bytes).unwrap();
    assert_eq!(
        document.blocks,
        vec![
            Block::Table {
                headers: Vec::new(),
                rows: vec![
                    vec![vec![text("Section Title")]],
                    vec![vec![text("Label")], vec![text("Value")]],
                ],
                header_spans: Vec::new(),
                row_spans: vec![vec![3], vec![1, 2]],
            },
            Block::Paragraph(vec![Inline::Italic(vec![text("Н.М.Кирьянова")])]),
        ]
    );
}

#[test]
fn docx_table_headers_require_word_header_flag() {
    let mut word_doc = WordDocument::new();
    word_doc.body.clear();

    let mut unflagged = Table::default();
    unflagged.rows.push(Row {
        cells: vec![Cell::with_text("28 Kasım 2025")],
        ..Default::default()
    });
    unflagged.rows.push(Row {
        cells: vec![Cell::with_text("Body")],
        ..Default::default()
    });
    word_doc.body.push(Arc::new(WordBlock::Table(unflagged)));

    let mut flagged = Table::default();
    flagged.rows.push(Row {
        props: RowProps {
            header: true,
            ..Default::default()
        },
        cells: vec![Cell::with_text("Name")],
        ..Default::default()
    });
    flagged.rows.push(Row {
        cells: vec![Cell::with_text("Value")],
        ..Default::default()
    });
    word_doc.body.push(Arc::new(WordBlock::Table(flagged)));

    let bytes = craft_docx::write(&word_doc).expect("craft-docx write");
    assert!(
        craft_docx::read(&bytes).is_ok(),
        "fixture must use craft-docx path"
    );
    let document = parse_docx(&bytes).unwrap();
    assert_eq!(
        document.blocks,
        vec![
            Block::Table {
                headers: Vec::new(),
                rows: vec![vec![vec![text("28 Kasım 2025")]], vec![vec![text("Body")]],],
                header_spans: Vec::new(),
                row_spans: vec![vec![1], vec![1]],
            },
            Block::Table {
                headers: vec![vec![text("Name")]],
                rows: vec![vec![vec![text("Value")]]],
                header_spans: vec![1],
                row_spans: vec![vec![1]],
            },
        ]
    );
}

#[test]
fn docx_legacy_fallback_handles_documents_craft_docx_rejects() {
    let document_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<document>
  <body>
    <p><r><t>Legacy</t></r></p>
  </body>
</document>"#;
    let bytes = make_zip(&[("word/document.xml", document_xml)]);
    assert!(
        craft_docx::read(&bytes).is_err(),
        "fixture must exercise the legacy fallback"
    );
    let document = parse_docx(&bytes).unwrap();
    assert_eq!(
        document.blocks,
        vec![Block::Paragraph(vec![text("Legacy")])]
    );
}

#[test]
fn docx_malformed_input_returns_parse_error() {
    let malformed = make_zip(&[("word/document.xml", "<w:document><w:body><w:p>")]);
    assert!(matches!(parse_docx(&malformed), Err(CoreError::Parse(_))));
    assert!(matches!(parse_docx(b"not a zip"), Err(CoreError::Parse(_))));
}

#[test]
fn xlsx_parses_sheets_shared_strings_gaps_types_and_order() {
    let workbook = r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="First" sheetId="1" r:id="rId1"/>
    <sheet name="Second &amp; More" sheetId="2" r:id="rId2"/>
  </sheets>
</workbook>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="worksheet" Target="/xl/worksheets/sheet2.xml"/>
  <Relationship Id="rId3" Type="sharedStrings" Target="sharedStrings.xml"/>
</Relationships>"#;
    let shared = r#"<?xml version="1.0" encoding="UTF-8"?>
<sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <si><t>Name</t></si>
  <si><r><t>Ric</t></r><r><t>h</t></r></si>
  <si><t xml:space="preserve"> spaced </t></si>
</sst>"#;
    let sheet1 = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="s"><v>0</v></c>
      <c r="C1" t="s"><v>1</v></c>
    </row>
    <row r="2">
      <c r="A2" t="inlineStr"><is><t>Inline</t></is></c>
      <c r="B2"><v>42</v></c>
      <c r="C2" t="b"><v>1</v></c>
      <c r="D2" t="str"><f>1+1</f><v>Formula</v></c>
    </row>
    <row r="3"><c r="A3"/></row>
  </sheetData>
</worksheet>"#;
    let sheet2 = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1" t="s"><v>2</v></c></row>
  </sheetData>
</worksheet>"#;
    let bytes = make_zip(&[
        ("xl/workbook.xml", workbook),
        ("xl/_rels/workbook.xml.rels", rels),
        ("xl/sharedStrings.xml", shared),
        ("xl/worksheets/sheet1.xml", sheet1),
        ("xl/worksheets/sheet2.xml", sheet2),
    ]);
    let document = parse_xlsx(&bytes).unwrap();
    assert_eq!(document.blocks.len(), 4);
    assert_eq!(
        document.blocks[0],
        Block::Heading {
            level: 2,
            inlines: vec![text("First")],
        }
    );
    assert_eq!(
        document.blocks[1],
        Block::Table {
            headers: vec![vec![text("Name")], Vec::new(), vec![text("Rich")]],
            rows: vec![vec![
                vec![text("Inline")],
                vec![text("42")],
                vec![text("TRUE")],
                vec![text("2")],
            ]],
            header_spans: Vec::new(),
            row_spans: Vec::new(),
        }
    );
    assert_eq!(
        document.blocks[2],
        Block::Heading {
            level: 2,
            inlines: vec![text("Second & More")],
        }
    );
    assert_eq!(
        document.blocks[3],
        Block::Table {
            headers: vec![vec![text(" spaced ")]],
            rows: Vec::new(),
            header_spans: Vec::new(),
            row_spans: Vec::new(),
        }
    );
}

#[test]
fn xlsx_formats_dates_percentages_currency_and_custom_numbers() {
    let workbook = r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Formats" sheetId="1" r:id="rId1"/>
  </sheets>
</workbook>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="styles" Target="styles.xml"/>
</Relationships>"#;
    let styles = r#"<?xml version="1.0" encoding="UTF-8"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <numFmts count="3">
    <numFmt numFmtId="164" formatCode="0.000"/>
    <numFmt numFmtId="165" formatCode="&quot;$&quot;#,##0.00"/>
    <numFmt numFmtId="166" formatCode="yyyy-mm-dd"/>
  </numFmts>
  <cellXfs count="8">
    <xf numFmtId="0"/>
    <xf numFmtId="14"/>
    <xf numFmtId="166"/>
    <xf numFmtId="9"/>
    <xf numFmtId="10"/>
    <xf numFmtId="4"/>
    <xf numFmtId="164"/>
    <xf numFmtId="165"/>
  </cellXfs>
</styleSheet>"#;
    let sheet = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><t>Date</t></is></c>
      <c r="B1" t="inlineStr"><is><t>IsoDate</t></is></c>
      <c r="C1" t="inlineStr"><is><t>Percent</t></is></c>
      <c r="D1" t="inlineStr"><is><t>Percent2</t></is></c>
      <c r="E1" t="inlineStr"><is><t>Number</t></is></c>
      <c r="F1" t="inlineStr"><is><t>Custom</t></is></c>
      <c r="G1" t="inlineStr"><is><t>Currency</t></is></c>
      <c r="H1" t="inlineStr"><is><t>General</t></is></c>
      <c r="I1" t="inlineStr"><is><t>Decimal</t></is></c>
      <c r="J1" t="inlineStr"><is><t>Bool</t></is></c>
    </row>
    <row r="2">
      <c r="A2" s="1"><v>46379</v></c>
      <c r="B2" s="2"><v>46379</v></c>
      <c r="C2" s="3"><v>0.12</v></c>
      <c r="D2" s="4"><v>0.125</v></c>
      <c r="E2" s="5"><v>1234.5</v></c>
      <c r="F2" s="6"><v>3.14159</v></c>
      <c r="G2" s="7"><v>1234.5</v></c>
      <c r="H2"><v>42</v></c>
      <c r="I2"><v>3.14</v></c>
      <c r="J2" t="b"><v>1</v></c>
    </row>
  </sheetData>
</worksheet>"#;
    let bytes = make_zip(&[
        ("xl/workbook.xml", workbook),
        ("xl/_rels/workbook.xml.rels", rels),
        ("xl/styles.xml", styles),
        ("xl/worksheets/sheet1.xml", sheet),
    ]);
    let document = parse_xlsx(&bytes).unwrap();
    assert_eq!(document.blocks.len(), 2);
    assert_eq!(
        document.blocks[1],
        Block::Table {
            headers: vec![
                vec![text("Date")],
                vec![text("IsoDate")],
                vec![text("Percent")],
                vec![text("Percent2")],
                vec![text("Number")],
                vec![text("Custom")],
                vec![text("Currency")],
                vec![text("General")],
                vec![text("Decimal")],
                vec![text("Bool")],
            ],
            rows: vec![vec![
                vec![text("12/23/2026")],
                vec![text("2026-12-23")],
                vec![text("12%")],
                vec![text("12.50%")],
                vec![text("1,234.50")],
                vec![text("3.142")],
                vec![text("$1,234.50")],
                vec![text("42")],
                vec![text("3.14")],
                vec![text("TRUE")],
            ]],
            header_spans: Vec::new(),
            row_spans: Vec::new(),
        }
    );
}

#[test]
fn xlsx_date1904_workbook_shifts_serial_dates() {
    let workbook = r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <workbookPr date1904="1"/>
  <sheets>
    <sheet name="Dates" sheetId="1" r:id="rId1"/>
  </sheets>
</workbook>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="styles" Target="styles.xml"/>
</Relationships>"#;
    let styles = r##"<?xml version="1.0" encoding="UTF-8"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <cellXfs count="2">
    <xf numFmtId="0"/>
    <xf numFmtId="14"/>
  </cellXfs>
</styleSheet>"##;
    let sheet = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1" t="inlineStr"><is><t>Date</t></is></c></row>
    <row r="2"><c r="A2" s="1"><v>44917</v></c></row>
  </sheetData>
</worksheet>"#;
    let bytes = make_zip(&[
        ("xl/workbook.xml", workbook),
        ("xl/_rels/workbook.xml.rels", rels),
        ("xl/styles.xml", styles),
        ("xl/worksheets/sheet1.xml", sheet),
    ]);
    let document = parse_xlsx(&bytes).unwrap();
    assert_eq!(
        document.blocks[1],
        Block::Table {
            headers: vec![vec![text("Date")]],
            rows: vec![vec![vec![text("12/23/2026")]]],
            header_spans: Vec::new(),
            row_spans: Vec::new(),
        }
    );
}

#[test]
fn xlsx_unknown_style_or_format_falls_back_to_general() {
    let workbook = r#"<workbook><sheets><sheet name="S" r:id="rId1"/></sheets></workbook>"#;
    let rels = r#"<Relationships><Relationship Id="rId1" Type="worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="styles" Target="styles.xml"/></Relationships>"#;
    let styles = r#"<styleSheet>
      <cellXfs count="2"><xf numFmtId="0"/><xf numFmtId="999"/></cellXfs>
    </styleSheet>"#;
    let sheet = r#"<worksheet><sheetData>
      <row r="1"><c r="A1" t="inlineStr"><is><t>V</t></is></c></row>
      <row r="2">
        <c r="A2" s="1"><v>42</v></c>
        <c r="B2" s="99"><v>3.5</v></c>
      </row>
    </sheetData></worksheet>"#;
    let bytes = make_zip(&[
        ("xl/workbook.xml", workbook),
        ("xl/_rels/workbook.xml.rels", rels),
        ("xl/styles.xml", styles),
        ("xl/worksheets/sheet1.xml", sheet),
    ]);
    let document = parse_xlsx(&bytes).unwrap();
    assert_eq!(
        document.blocks[1],
        Block::Table {
            headers: vec![vec![text("V")]],
            rows: vec![vec![vec![text("42")], vec![text("3.5")]]],
            header_spans: Vec::new(),
            row_spans: Vec::new(),
        }
    );
}

#[test]
fn pptx_orders_slides_numerically_and_handles_empty_slides() {
    let slide2 = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
       xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:cSld><p:spTree><p:sp><p:txBody>
    <a:p><a:r><a:rPr b="1"/><a:t>Title 2</a:t></a:r></a:p>
    <a:p><a:r><a:t>Body</a:t></a:r><a:r><a:rPr i="1"/><a:t> Italic</a:t></a:r></a:p>
    <a:p/>
  </p:txBody></p:sp></p:spTree></p:cSld>
</p:sld>"#;
    let slide10 = r#"<?xml version="1.0" encoding="UTF-8"?>
<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
       xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main">
  <p:cSld><p:spTree><p:sp><p:txBody><a:p/></p:txBody></p:sp></p:spTree></p:cSld>
</p:sld>"#;
    let bytes = make_zip(&[
        ("ppt/slides/slide10.xml", slide10),
        ("ppt/slides/slide2.xml", slide2),
    ]);
    let document = parse_pptx(&bytes).unwrap();
    assert_eq!(document.blocks.len(), 3);
    assert_eq!(
        document.blocks[0],
        Block::Heading {
            level: 2,
            inlines: vec![Inline::Bold(vec![text("Title 2")])],
        }
    );
    assert_eq!(
        document.blocks[1],
        Block::Paragraph(vec![text("Body"), Inline::Italic(vec![text(" Italic")])])
    );
    assert_eq!(
        document.blocks[2],
        Block::Heading {
            level: 2,
            inlines: vec![text("Slide 10")],
        }
    );
}

#[test]
fn pptx_craft_path_parses_title_runs_table_and_empty_slide() {
    let mut presentation = Presentation::default();
    let mut slide = Slide {
        id: SlideId(2),
        ..Default::default()
    };
    slide.shapes = vec![
        Shape {
            id: ShapeId(3),
            ph: Some(Placeholder {
                kind: PhType::Title,
                ..Default::default()
            }),
            text: Some(TextBody::from_text("Deck Title")),
            ..Default::default()
        },
        Shape {
            id: ShapeId(4),
            text: Some(TextBody {
                paragraphs: vec![
                    PptxParagraph {
                        runs: vec![
                            Run::with(
                                "Bold",
                                RunProps {
                                    bold: Some(true),
                                    ..Default::default()
                                },
                            ),
                            Run::with(" and ", RunProps::default()),
                            Run::with(
                                "italic",
                                RunProps {
                                    italic: Some(true),
                                    ..Default::default()
                                },
                            ),
                            Run::with(
                                " strike",
                                RunProps {
                                    strike: Some(PptxStrike::Single),
                                    ..Default::default()
                                },
                            ),
                        ],
                        ..Default::default()
                    },
                    PptxParagraph::new("Second paragraph"),
                ],
                ..Default::default()
            }),
            ..Default::default()
        },
        Shape {
            id: ShapeId(5),
            kind: ShapeKind::Table({
                let mut table = PptxTable::new(2, 2, 400.0, 30.0);
                let cells = [("H1", 0, 0), ("H2", 0, 1), ("A", 1, 0), ("B", 1, 1)];
                for (label, row, column) in cells {
                    if let Some(cell) = table.cell_mut(row, column) {
                        cell.text = TextBody::from_text(label);
                    }
                }
                table
            }),
            ..Default::default()
        },
    ];
    presentation.slides.push(Arc::new(slide));

    let mut empty_slide = Slide {
        id: SlideId(20),
        ..Default::default()
    };
    empty_slide.shapes = vec![Shape {
        id: ShapeId(21),
        ph: Some(Placeholder {
            kind: PhType::Body,
            ..Default::default()
        }),
        text: Some(TextBody::default()),
        ..Default::default()
    }];
    presentation.slides.push(Arc::new(empty_slide));
    presentation.fix_next_id();

    let bytes = craft_pptx::export(&presentation, &PptxPlain).expect("craft-pptx export");
    assert!(
        craft_pptx::import(&bytes, &PptxPlain).is_ok(),
        "fixture must use craft-pptx path"
    );
    let document = parse_pptx(&bytes).unwrap();
    assert_eq!(
        document.blocks,
        vec![
            Block::Heading {
                level: 2,
                inlines: vec![text("Deck Title")],
            },
            Block::Paragraph(vec![
                Inline::Bold(vec![text("Bold")]),
                text(" and "),
                Inline::Italic(vec![text("italic")]),
                Inline::Strikethrough(vec![text(" strike")]),
            ]),
            Block::Paragraph(vec![text("Second paragraph")]),
            Block::Table {
                headers: vec![vec![text("H1")], vec![text("H2")]],
                rows: vec![vec![vec![text("A")], vec![text("B")]]],
                header_spans: Vec::new(),
                row_spans: Vec::new(),
            },
            Block::Heading {
                level: 2,
                inlines: vec![text("Slide 2")],
            },
        ]
    );
}

#[test]
fn pptx_malformed_input_returns_parse_error() {
    assert!(matches!(parse_pptx(b"not a zip"), Err(CoreError::Parse(_))));
    let malformed = make_zip(&[("ppt/presentation.xml", "<p:presentation><p:sldIdLst>")]);
    assert!(matches!(parse_pptx(&malformed), Err(CoreError::Parse(_))));
}

#[test]
fn malformed_and_missing_office_parts_return_parse_errors() {
    assert!(matches!(parse_docx(b"not a zip"), Err(CoreError::Parse(_))));
    assert!(matches!(parse_xlsx(b"not a zip"), Err(CoreError::Parse(_))));
    assert!(matches!(parse_pptx(b"not a zip"), Err(CoreError::Parse(_))));

    let empty_zip = make_zip(&[]);
    assert!(matches!(parse_docx(&empty_zip), Err(CoreError::Parse(_))));
    assert!(matches!(parse_xlsx(&empty_zip), Err(CoreError::Parse(_))));
    assert!(matches!(parse_pptx(&empty_zip), Err(CoreError::Parse(_))));

    let malformed_docx = make_zip(&[("word/document.xml", "<w:document><w:body><w:p>")]);
    assert!(matches!(
        parse_docx(&malformed_docx),
        Err(CoreError::Parse(_))
    ));

    let missing_sheet = make_zip(&[
        (
            "xl/workbook.xml",
            r#"<workbook><sheets><sheet name="S" r:id="rId1"/></sheets></workbook>"#,
        ),
        (
            "xl/_rels/workbook.xml.rels",
            r#"<Relationships><Relationship Id="rId1" Type="worksheet" Target="worksheets/sheet1.xml"/></Relationships>"#,
        ),
    ]);
    assert!(matches!(
        parse_xlsx(&missing_sheet),
        Err(CoreError::Parse(_))
    ));

    let no_slides = make_zip(&[("ppt/presentation.xml", "<p:presentation/>")]);
    assert!(matches!(parse_pptx(&no_slides), Err(CoreError::Parse(_))));
}

fn cell_strings(cells: &[Vec<Inline>]) -> Vec<String> {
    cells
        .iter()
        .map(|cell| match cell.as_slice() {
            [Inline::Text(text)] => text.clone(),
            [] => String::new(),
            other => format!("{other:?}"),
        })
        .collect()
}

fn xlsx_fixture(styles: &str, sheet: &str) -> Vec<u8> {
    let workbook = r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="Sheet1" sheetId="1" r:id="rId1"/>
  </sheets>
</workbook>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="styles" Target="styles.xml"/>
</Relationships>"#;
    make_zip(&[
        ("xl/workbook.xml", workbook),
        ("xl/_rels/workbook.xml.rels", rels),
        ("xl/styles.xml", styles),
        ("xl/worksheets/sheet1.xml", sheet),
    ])
}

#[test]
fn xlsx_region_lookup_and_turkish_region_conventions() {
    assert_eq!(xlsx_region_for_language("tr").tag, "tr-TR");
    assert_eq!(xlsx_region_for_language(" TR ").tag, "tr-TR");
    assert_eq!(xlsx_region_for_language("tr-TR").tag, "tr-TR");
    assert_eq!(xlsx_region_for_language("de").tag, "de-DE");
    assert_eq!(xlsx_region_for_language("DE").tag, "de-DE");
    assert_eq!(xlsx_region_for_language("en").tag, "en-US");
    assert_eq!(xlsx_region_for_language("fr").tag, "en-US");

    assert_eq!(TR_TR.decimal, ',');
    assert_eq!(TR_TR.group, '.');
    assert_eq!(TR_TR.grouping, Grouping::Thousands);
    assert_eq!(TR_TR.date_order, DateOrder::Dmy);
    assert_eq!(TR_TR.date_sep, '.');
    assert_eq!(TR_TR.time_sep, ':');
    assert_eq!(TR_TR.short_date, "dd.mm.yyyy");
    assert_eq!(TR_TR.datetime, "dd.mm.yyyy hh:mm");
    assert_eq!(TR_TR.long_date, "d MMMM yyyy dddd");
    assert_eq!(TR_TR.short_time, "hh:mm");
    assert_eq!(TR_TR.long_time, "hh:mm:ss");
    assert_eq!(TR_TR.months.len(), 12);
    assert_eq!(TR_TR.months[0], "Ocak");
    assert_eq!(TR_TR.months[11], "Aralık");
    assert_eq!(TR_TR.months_abbr.len(), 12);
    assert_eq!(TR_TR.months_abbr[11], "Ara");
    assert_eq!(TR_TR.weekdays.len(), 7);
    assert_eq!(TR_TR.weekdays[0], "Pazar");
    assert_eq!(TR_TR.weekdays[6], "Cumartesi");
    assert_eq!(TR_TR.weekdays_abbr.len(), 7);
    assert_eq!(TR_TR.am_pm, ["ÖÖ", "ÖS"]);
    assert_eq!(TR_TR.currency, "₺");
    assert!(TR_TR.currency_format.contains("₺"));
    assert!(TR_TR.currency_format_int.contains("₺"));
}

#[test]
fn xlsx_regional_number_and_date_formatting_follow_the_region() {
    let styles = r##"<?xml version="1.0" encoding="UTF-8"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <numFmts count="4">
    <numFmt numFmtId="164" formatCode="#,##0.00"/>
    <numFmt numFmtId="165" formatCode="dd mmmm yyyy"/>
    <numFmt numFmtId="166" formatCode="0.00%"/>
    <numFmt numFmtId="167" formatCode="h:mm AM/PM"/>
  </numFmts>
  <cellXfs count="8">
    <xf numFmtId="0"/>
    <xf numFmtId="164"/>
    <xf numFmtId="14"/>
    <xf numFmtId="22"/>
    <xf numFmtId="165"/>
    <xf numFmtId="166"/>
    <xf numFmtId="4"/>
    <xf numFmtId="167"/>
  </cellXfs>
</styleSheet>"##;
    let sheet = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><t>General</t></is></c>
      <c r="B1" t="inlineStr"><is><t>CustomNumber</t></is></c>
      <c r="C1" t="inlineStr"><is><t>BuiltinNumber</t></is></c>
      <c r="D1" t="inlineStr"><is><t>Date14</t></is></c>
      <c r="E1" t="inlineStr"><is><t>DateTime22</t></is></c>
      <c r="F1" t="inlineStr"><is><t>MonthName</t></is></c>
      <c r="G1" t="inlineStr"><is><t>Percent</t></is></c>
      <c r="H1" t="inlineStr"><is><t>TwelveHour</t></is></c>
    </row>
    <row r="2">
      <c r="A2"><v>1.5</v></c>
      <c r="B2" s="1"><v>1234.5</v></c>
      <c r="C2" s="6"><v>1234.5</v></c>
      <c r="D2" s="2"><v>46379</v></c>
      <c r="E2" s="3"><v>46379.5</v></c>
      <c r="F2" s="4"><v>46379</v></c>
      <c r="G2" s="5"><v>0.1234</v></c>
      <c r="H2" s="7"><v>46379.25</v></c>
    </row>
  </sheetData>
</worksheet>"#;
    let bytes = xlsx_fixture(styles, sheet);

    let expected = |general: &str,
                    custom: &str,
                    builtin: &str,
                    date: &str,
                    datetime: &str,
                    month: &str,
                    percent: &str,
                    twelve: &str| {
        [
            general, custom, builtin, date, datetime, month, percent, twelve,
        ]
        .into_iter()
        .map(str::to_string)
        .collect::<Vec<_>>()
    };

    let en = parse_xlsx(&bytes).expect("en-US parse");
    let Block::Table { rows, .. } = &en.blocks[1] else {
        panic!("expected table");
    };
    assert_eq!(
        cell_strings(&rows[0]),
        expected(
            "1.5",
            "1,234.50",
            "1,234.50",
            "12/23/2026",
            "12/23/2026 12:00",
            "23 December 2026",
            "12.34%",
            "6:00 AM",
        )
    );

    for region in [&TR_TR, xlsx_region_for_language("de")] {
        let doc = parse_xlsx_with_region(&bytes, region).expect("regional parse");
        let Block::Table { rows, .. } = &doc.blocks[1] else {
            panic!("expected table");
        };
        assert_eq!(
            cell_strings(&rows[0]),
            expected(
                "1,5",
                "1.234,50",
                "1.234,50",
                "23.12.2026",
                "23.12.2026 12:00",
                if region.tag == "tr-TR" {
                    "23 Aralık 2026"
                } else {
                    "23 Dezember 2026"
                },
                "12,34%",
                if region.tag == "tr-TR" {
                    "6:00 ÖÖ"
                } else {
                    "6:00 AM"
                },
            )
        );
    }
}

#[test]
fn xlsx_formulas_are_recalculated_with_formats_errors_and_shared_formulas() {
    let styles = r##"<?xml version="1.0" encoding="UTF-8"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <cellXfs count="2">
    <xf numFmtId="0"/>
    <xf numFmtId="4"/>
  </cellXfs>
</styleSheet>"##;
    let long_formula = "X".repeat(250);
    let sheet = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><t>Header</t></is></c>
    </row>
    <row r="2">
      <c r="A2"><f>1+1</f><v>2</v></c>
      <c r="B2" s="1"><f>A2*2</f><v>4</v></c>
      <c r="C2" t="str"><f>CONCAT("a","b")</f><v>ab</v></c>
      <c r="D2" t="b"><f>1=1</f><v>1</v></c>
      <c r="E2" t="e"><f>1/0</f><v>#DIV/0!</v></c>
      <c r="F2"><f>SUM(A2:B2)</f></c>
      <c r="G2"><f>  A2  *  2  </f></c>
      <c r="H2" t="d"><f>DATE(2026,12,23)</f><v>2026-12-23</v></c>
    </row>
    <row r="3">
      <c r="A3"><f t="shared" ref="A3:A4" si="0">SUM(1,2)</f></c>
      <c r="C3"><f t="shared" si="0"/><v>7</v></c>
      <c r="D3"><f>{long_formula}</f></c>
    </row>
  </sheetData>
</worksheet>"#
    );
    let bytes = xlsx_fixture(styles, &sheet);
    let document = parse_xlsx(&bytes).expect("xlsx parse");
    let Block::Table { rows, .. } = &document.blocks[1] else {
        panic!("expected table");
    };
    assert_eq!(
        cell_strings(&rows[0]),
        vec!["2", "4.00", "ab", "TRUE", "#DIV/0!", "6", "4", "46379",]
    );
    assert_eq!(cell_strings(&rows[1]), vec!["3", "", "3", "#NAME?"]);
}

fn xlsx_multi_sheet_fixture(styles: &str, sheets: &[(&str, &str)]) -> Vec<u8> {
    let mut workbook = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
          xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>"#,
    );
    let mut rels = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
    );
    let mut entries: Vec<(String, String)> = Vec::new();
    for (index, (name, sheet)) in sheets.iter().enumerate() {
        let id = index + 1;
        workbook.push_str(&format!(
            r#"<sheet name="{name}" sheetId="{id}" r:id="rId{id}"/>"#
        ));
        rels.push_str(&format!(
            r#"<Relationship Id="rId{id}" Type="worksheet" Target="worksheets/sheet{id}.xml"/>"#
        ));
        entries.push((format!("xl/worksheets/sheet{id}.xml"), (*sheet).to_string()));
    }
    workbook.push_str("</sheets></workbook>");
    rels.push_str(&format!(
        r#"<Relationship Id="rId{}" Type="styles" Target="styles.xml"/></Relationships>"#,
        sheets.len() + 1
    ));
    entries.push(("xl/workbook.xml".to_string(), workbook));
    entries.push(("xl/_rels/workbook.xml.rels".to_string(), rels));
    entries.push(("xl/styles.xml".to_string(), styles.to_string()));
    let refs: Vec<(&str, &str)> = entries
        .iter()
        .map(|(name, content)| (name.as_str(), content.as_str()))
        .collect();
    make_zip(&refs)
}

#[test]
fn xlsx_gridcraft_evaluates_formulas_and_cross_sheet_references() {
    let styles = r##"<?xml version="1.0" encoding="UTF-8"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <numFmts count="1">
    <numFmt numFmtId="164" formatCode="0.000"/>
  </numFmts>
  <cellXfs count="5">
    <xf numFmtId="0"/>
    <xf numFmtId="4"/>
    <xf numFmtId="14"/>
    <xf numFmtId="10"/>
    <xf numFmtId="164"/>
  </cellXfs>
</styleSheet>"##;
    let sheet1 = r##"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><t>A</t></is></c>
      <c r="B1" t="inlineStr"><is><t>B</t></is></c>
      <c r="C1" t="inlineStr"><is><t>C</t></is></c>
      <c r="D1" t="inlineStr"><is><t>D</t></is></c>
    </row>
    <row r="2">
      <c r="A2"><v>2</v></c>
      <c r="B2"><v>15</v></c>
      <c r="C2"><v>10</v></c>
    </row>
    <row r="3">
      <c r="A3"><v>4</v></c>
      <c r="B3"><v>20</v></c>
      <c r="C3"><v>30</v></c>
    </row>
    <row r="4">
      <c r="A4"><v>6</v></c>
    </row>
    <row r="5">
      <c r="A5"><f>SUM(A2:A4)</f><v>999</v></c>
      <c r="B5"><f>A2*2+3</f><v>999</v></c>
      <c r="C5"><f>IF(B2&gt;10,"büyük","küçük")</f></c>
      <c r="D5"><f>AVERAGE(A2:A4)</f></c>
    </row>
    <row r="6">
      <c r="A6" t="str"><f>CONCATENATE("a","b","c")</f><v>wrong</v></c>
      <c r="B6"><f>1/0</f></c>
      <c r="C6"><f>A5+B5</f></c>
      <c r="D6"><f>TEXT(1234.5,"#,##0.00")</f></c>
    </row>
    <row r="7">
      <c r="A7"><f>Sheet2!A1</f></c>
      <c r="B7"><f>Sheet2!A1/2</f></c>
      <c r="C7"><f>SUM(Sheet2!A1:A2)</f></c>
      <c r="D7"><f>IF(Sheet2!A1=99,"ok","no")</f></c>
    </row>
    <row r="8">
      <c r="A8" s="4"><f>1/8</f></c>
      <c r="B8" s="2"><f>DATE(2026,12,23)</f></c>
      <c r="C8" s="3"><f>1/8</f></c>
      <c r="D8" s="1"><f>A2+B2</f></c>
    </row>
  </sheetData>
</worksheet>"##;
    let sheet2 = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1"><c r="A1"><v>99</v></c></row>
    <row r="2"><c r="A2"><v>1</v></c></row>
  </sheetData>
</worksheet>"#;
    let bytes = xlsx_multi_sheet_fixture(styles, &[("Calc", sheet1), ("Sheet2", sheet2)]);
    let document = parse_xlsx(&bytes).expect("xlsx formula parse");
    assert_eq!(document.blocks.len(), 4);
    assert_eq!(
        document.blocks[0],
        Block::Heading {
            level: 2,
            inlines: vec![text("Calc")],
        }
    );
    let Block::Table { headers, rows, .. } = &document.blocks[1] else {
        panic!("expected Calc table");
    };
    assert_eq!(cell_strings(headers), vec!["A", "B", "C", "D"]);
    assert_eq!(cell_strings(&rows[0]), vec!["2", "15", "10"]);
    assert_eq!(cell_strings(&rows[1]), vec!["4", "20", "30"]);
    assert_eq!(cell_strings(&rows[2]), vec!["6"]);
    assert_eq!(cell_strings(&rows[3]), vec!["12", "7", "büyük", "4"]);
    assert_eq!(
        cell_strings(&rows[4]),
        vec!["abc", "#DIV/0!", "19", "1,234.50"]
    );
    assert_eq!(cell_strings(&rows[5]), vec!["99", "49.5", "100", "ok"]);
    assert_eq!(
        cell_strings(&rows[6]),
        vec!["0.125", "12/23/2026", "12.50%", "17.00"]
    );
    assert_eq!(
        document.blocks[2],
        Block::Heading {
            level: 2,
            inlines: vec![text("Sheet2")],
        }
    );
    let Block::Table { headers, rows, .. } = &document.blocks[3] else {
        panic!("expected Sheet2 table");
    };
    assert_eq!(cell_strings(headers), vec!["99"]);
    assert_eq!(cell_strings(&rows[0]), vec!["1"]);

    let tr = parse_xlsx_with_region(&bytes, &TR_TR).expect("turkish formula parse");
    let Block::Table { rows, .. } = &tr.blocks[1] else {
        panic!("expected Calc table");
    };
    assert_eq!(
        cell_strings(&rows[6]),
        vec!["0,125", "23.12.2026", "12,50%", "17,00"]
    );
}

#[test]
fn xlsx_gridcraft_read_failure_falls_back_to_legacy_parser() {
    let styles = r##"<?xml version="1.0" encoding="UTF-8"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <cellXfs count="2">
    <xf numFmtId="0"/>
    <xf numFmtId="14"/>
  </cellXfs>
</styleSheet>"##;
    let workbook = r#"<?xml version="1.0" encoding="UTF-8"?>
<package>
  <workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"
            xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
    <sheets>
      <sheet name="Sheet1" sheetId="1" r:id="rId1"/>
    </sheets>
  </workbook>
</package>"#;
    let rels = r#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="styles" Target="styles.xml"/>
</Relationships>"#;
    let sheet = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData>
    <row r="1">
      <c r="A1" t="inlineStr"><is><t>V</t></is></c>
    </row>
    <row r="2">
      <c r="A2" s="1"><v>46379</v></c>
      <c r="B2"><f>1+1</f></c>
      <c r="C2"><f>2+2</f><v>4</v></c>
    </row>
  </sheetData>
</worksheet>"#;
    let bytes = make_zip(&[
        ("xl/workbook.xml", workbook),
        ("xl/_rels/workbook.xml.rels", rels),
        ("xl/styles.xml", styles),
        ("xl/worksheets/sheet1.xml", sheet),
    ]);
    assert!(
        gridcraft_xlsx::read_xlsx(&bytes).is_err(),
        "fixture must be rejected by GridCraft so the legacy fallback runs"
    );
    let document = parse_xlsx(&bytes).expect("legacy fallback parse");
    assert_eq!(
        document.blocks[1],
        Block::Table {
            headers: vec![vec![text("V")]],
            rows: vec![vec![
                vec![text("12/23/2026")],
                vec![text("=1+1")],
                vec![text("4")],
            ]],
            header_spans: Vec::new(),
            row_spans: Vec::new(),
        }
    );
}

fn column_label(mut index: usize) -> String {
    let mut label = String::new();
    loop {
        label.insert(0, char::from(b'A' + (index % 26) as u8));
        if index < 26 {
            break;
        }
        index = index / 26 - 1;
    }
    label
}

#[test]
fn xlsx_gridcraft_conversion_caps_sheets_rows_and_columns() {
    let styles = r#"<?xml version="1.0" encoding="UTF-8"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <cellXfs count="1"><xf numFmtId="0"/></cellXfs>
</styleSheet>"#;
    let mut big_sheet = String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
    );
    for row in 1..=505usize {
        big_sheet.push_str(&format!(r#"<row r="{row}">"#));
        for column in 0..60usize {
            let reference = format!("{}{}", column_label(column), row);
            big_sheet.push_str(&format!(r#"<c r="{reference}"><v>{row}</v></c>"#));
        }
        big_sheet.push_str("</row>");
    }
    big_sheet.push_str("</sheetData></worksheet>");
    let small_sheet = r#"<?xml version="1.0" encoding="UTF-8"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <sheetData><row r="1"><c r="A1"><v>1</v></c></row></sheetData>
</worksheet>"#;
    let names: Vec<String> = (1..=52).map(|index| format!("Sheet{index}")).collect();
    let sheets_xml: Vec<String> = (0..52)
        .map(|index| {
            if index == 0 {
                big_sheet.clone()
            } else {
                small_sheet.to_string()
            }
        })
        .collect();
    let sheets: Vec<(&str, &str)> = names
        .iter()
        .zip(sheets_xml.iter())
        .map(|(name, sheet)| (name.as_str(), sheet.as_str()))
        .collect();
    let bytes = xlsx_multi_sheet_fixture(styles, &sheets);
    let document = parse_xlsx(&bytes).expect("capped xlsx parse");
    assert_eq!(document.blocks.len(), 100);
    let Block::Table { headers, rows, .. } = &document.blocks[1] else {
        panic!("expected table");
    };
    assert_eq!(headers.len(), 50);
    assert_eq!(rows.len(), 499);
    assert!(rows.iter().all(|row| row.len() <= 50));
}
