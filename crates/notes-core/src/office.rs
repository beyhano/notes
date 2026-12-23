//! Native Office document parsers (DOCX, XLSX, PPTX) producing the shared IR.
//!
//! Documents are ZIP archives containing XML parts. Parsing is local and
//! static: no external tools are invoked. Decompressed entries and totals are
//! capped to protect against zip bombs, and malformed XML/archives return
//! `CoreError::Parse` instead of panicking.

use std::collections::HashMap;
use std::io::{Cursor, Read};

use craft_pptx::text::{Action as PptxAction, Strike as PptxStrike};
use craft_pptx::{
    Paragraph as PptxParagraph, PhType, Plain as PptxPlain, Presentation as PptxPresentation,
    RunProps as PptxRunProps, Shape as PptxShape, ShapeKind as PptxShapeKind, Table as PptxTable,
    TextBody as PptxTextBody,
};
use craft_wordmodel::props::VMerge;
use craft_wordmodel::section::NumFormat;
use craft_wordmodel::{
    Block as WordBlock, Blocks as WordBlocks, CharProps as WordCharProps, Document as WordDocument,
    Paragraph as WordParagraph, Table as WordTable,
};
use gridcraft_calc::Calc;
use gridcraft_core::region::{DateOrder, Grouping};
use gridcraft_core::{DateSystem, Region, Value};
use gridcraft_model::{Sheet, StyleTable};
use gridcraft_numfmt::{NumberFormat, format_value_in};
use quick_xml::XmlVersion;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::{BytesStart, Event};
use quick_xml::reader::Reader;
use zip::ZipArchive;
use zip::result::ZipError;

use crate::document::{Block, Document, Inline, push_inline};
use crate::error::{CoreError, Result};

const MAX_ENTRY_BYTES: u64 = 32 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 96 * 1024 * 1024;
const MAX_SHEET_ROWS: usize = 500;
const MAX_SHEET_COLUMNS: usize = 50;
const MAX_XLSX_SHEETS: usize = 50;
const MAX_DOCX_OUTPUT_BLOCKS: usize = 10_000;
const MAX_DOCX_TABLE_ROWS: usize = 2_000;
const MAX_DOCX_TABLE_COLUMNS: usize = 100;
const MAX_DOCX_CELL_TABLE_DEPTH: usize = 18;
const MAX_PPTX_SLIDES: usize = 500;
const MAX_PPTX_OUTPUT_UNITS: usize = 10_000;
const MAX_PPTX_TABLE_ROWS: usize = 2_000;
const MAX_PPTX_TABLE_COLUMNS: usize = 100;
const MAX_PPTX_SHAPES_PER_SLIDE: usize = 2_000;
const MAX_PPTX_GROUP_DEPTH: usize = 16;
const MAX_FORMULA_DISPLAY_CHARS: usize = 200;

/// Turkish (Türkiye) regional conventions. GridCraft ships no Turkish region, so every field
/// follows CLDR-style Turkish formatting: comma decimal, dot grouping, day-first dates, Turkish
/// month/weekday names, `ÖÖ`/`ÖS`, and the lira symbol after the amount.
pub static TR_TR: Region = Region {
    tag: "tr-TR",
    name: "Türkçe (Türkiye)",
    lcid: 0x041f,
    decimal: ',',
    group: '.',
    grouping: Grouping::Thousands,
    date_order: DateOrder::Dmy,
    date_sep: '.',
    time_sep: ':',
    short_date: "dd.mm.yyyy",
    long_date: "d MMMM yyyy dddd",
    short_time: "hh:mm",
    long_time: "hh:mm:ss",
    datetime: "dd.mm.yyyy hh:mm",
    months: [
        "Ocak", "Şubat", "Mart", "Nisan", "Mayıs", "Haziran", "Temmuz", "Ağustos", "Eylül", "Ekim",
        "Kasım", "Aralık",
    ],
    months_abbr: [
        "Oca", "Şub", "Mar", "Nis", "May", "Haz", "Tem", "Ağu", "Eyl", "Eki", "Kas", "Ara",
    ],
    months_genitive: None,
    weekdays: [
        "Pazar",
        "Pazartesi",
        "Salı",
        "Çarşamba",
        "Perşembe",
        "Cuma",
        "Cumartesi",
    ],
    weekdays_abbr: ["Paz", "Pzt", "Sal", "Çar", "Per", "Cum", "Cmt"],
    am_pm: ["ÖÖ", "ÖS"],
    currency: "₺",
    currency_format: "#,##0.00 \"₺\"",
    currency_format_int: "#,##0 \"₺\"",
};

/// Maps an application language code to the XLSX display region.
///
/// `tr` uses the custom [`TR_TR`] region, `de` uses GridCraft's `de-DE`, and everything else
/// falls back to `en-US`. Matching is case-insensitive and ignores surrounding whitespace and a
/// regional subtag (`tr-TR`).
pub fn xlsx_region_for_language(code: &str) -> &'static Region {
    let normalized = code.trim().to_ascii_lowercase();
    let language = normalized.split(['-', '_']).next().unwrap_or("");
    match language {
        "tr" => &TR_TR,
        "de" => gridcraft_core::region::lookup("de-DE"),
        _ => &gridcraft_core::region::EN_US,
    }
}

fn parse_error(message: impl AsRef<str>) -> CoreError {
    let text = message.as_ref();
    let mut end = text.len().min(240);
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    CoreError::Parse(text[..end].to_string())
}

#[derive(Debug, Clone, Default)]
struct XmlNode {
    name: String,
    attrs: Vec<(String, String)>,
    text: String,
    children: Vec<XmlNode>,
}

impl XmlNode {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    fn child(&self, name: &str) -> Option<&XmlNode> {
        self.children.iter().find(|child| child.name == name)
    }

    fn find_first(&self, name: &str) -> Option<&XmlNode> {
        if self.name == name {
            return Some(self);
        }
        for child in &self.children {
            if let Some(found) = child.find_first(name) {
                return Some(found);
            }
        }
        None
    }

    fn text_content(&self) -> String {
        let mut output = String::new();
        self.append_text(&mut output);
        output
    }

    fn append_text(&self, output: &mut String) {
        output.push_str(&self.text);
        for child in &self.children {
            child.append_text(output);
        }
    }
}

fn node_from_start(start: &BytesStart<'_>) -> Result<XmlNode> {
    let name = start.name().local_name().into_inner().to_string();
    let mut attrs = Vec::new();
    for attribute in start.attributes() {
        let attribute =
            attribute.map_err(|err| parse_error(format!("invalid XML attribute: {err}")))?;
        let key = attribute.key.local_name().into_inner().to_string();
        let value = attribute
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(|err| parse_error(format!("invalid XML attribute value: {err}")))?
            .into_owned();
        attrs.push((key, value));
    }
    Ok(XmlNode {
        name,
        attrs,
        text: String::new(),
        children: Vec::new(),
    })
}

fn append_xml_text(stack: &mut [XmlNode], text: &str) {
    if let Some(node) = stack.last_mut() {
        node.text.push_str(text);
    }
}

fn parse_xml(bytes: &[u8]) -> Result<XmlNode> {
    let text =
        std::str::from_utf8(bytes).map_err(|_| parse_error("XML part is not valid UTF-8"))?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut reader = Reader::from_str(text);
    reader.config_mut().trim_text(false);
    let mut stack = vec![XmlNode::default()];
    loop {
        let event = reader
            .read_event()
            .map_err(|err| parse_error(format!("invalid XML: {err}")))?;
        match event {
            Event::Start(start) => {
                let node = node_from_start(&start)?;
                stack.push(node);
            }
            Event::Empty(start) => {
                let node = node_from_start(&start)?;
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(node);
                }
            }
            Event::End(_) => {
                if stack.len() > 1
                    && let Some(node) = stack.pop()
                    && let Some(parent) = stack.last_mut()
                {
                    parent.children.push(node);
                }
            }
            Event::Text(text) => {
                let content = text.xml10_content();
                append_xml_text(&mut stack, &content);
            }
            Event::CData(data) => {
                let content = data.into_inner();
                append_xml_text(&mut stack, &content);
            }
            Event::GeneralRef(reference) => {
                let resolved = match reference.resolve_char_ref() {
                    Ok(Some(ch)) => ch.to_string(),
                    _ => resolve_predefined_entity(&reference)
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("&{};", reference.as_ref())),
                };
                append_xml_text(&mut stack, &resolved);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if stack.len() > 1 {
        return Err(parse_error("XML document has unclosed elements"));
    }
    Ok(stack.into_iter().next().unwrap_or_default())
}

struct OfficeArchive<'a> {
    archive: ZipArchive<Cursor<&'a [u8]>>,
    total_read: u64,
}

impl<'a> OfficeArchive<'a> {
    fn new(bytes: &'a [u8]) -> Result<Self> {
        let archive = ZipArchive::new(Cursor::new(bytes))
            .map_err(|err| parse_error(format!("invalid Office archive: {err}")))?;
        Ok(Self {
            archive,
            total_read: 0,
        })
    }

    fn read_entry(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        let file = match self.archive.by_name(name) {
            Ok(file) => file,
            Err(ZipError::FileNotFound) => return Ok(None),
            Err(err) => {
                return Err(parse_error(format!("invalid Office archive: {err}")));
            }
        };
        if file.size() > MAX_ENTRY_BYTES {
            return Err(parse_error("Office archive entry exceeds size limit"));
        }
        let remaining = MAX_TOTAL_BYTES.saturating_sub(self.total_read);
        let limit = MAX_ENTRY_BYTES.min(remaining);
        if limit == 0 {
            return Err(parse_error("Office archive exceeds total size limit"));
        }
        let mut data = Vec::new();
        let mut limited = file.take(limit.saturating_add(1));
        limited
            .read_to_end(&mut data)
            .map_err(|err| parse_error(format!("could not read Office entry: {err}")))?;
        if data.len() as u64 > limit {
            return Err(parse_error("Office archive entry exceeds size limit"));
        }
        self.total_read = self.total_read.saturating_add(data.len() as u64);
        Ok(Some(data))
    }

    fn read_xml(&mut self, name: &str) -> Result<Option<XmlNode>> {
        match self.read_entry(name)? {
            Some(bytes) => Ok(Some(parse_xml(&bytes)?)),
            None => Ok(None),
        }
    }

    fn slide_entries(&self) -> Result<Vec<(u32, String)>> {
        let mut slides = Vec::new();
        for name in self.archive.file_names() {
            let name = name
                .map_err(|err| parse_error(format!("invalid archive entry name: {err}")))?
                .into_owned();
            let Some(number) = name
                .strip_prefix("ppt/slides/slide")
                .and_then(|rest| rest.strip_suffix(".xml"))
            else {
                continue;
            };
            if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
                continue;
            }
            if let Ok(number) = number.parse::<u32>() {
                slides.push((number, name));
            }
        }
        slides.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
        Ok(slides)
    }
}

fn has_visible_content(inlines: &[Inline]) -> bool {
    inlines.iter().any(|inline| match inline {
        Inline::Text(text) => !text.trim().is_empty(),
        Inline::LineBreak => false,
        _ => true,
    })
}

// ---------------------------------------------------------------------------
// DOCX
// ---------------------------------------------------------------------------

struct DocxParagraph {
    inlines: Vec<Inline>,
    style: Option<String>,
    is_list: bool,
}

fn heading_level_from_style(style: &str) -> Option<u8> {
    let normalized: String = style
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .map(|ch| ch.to_ascii_lowercase())
        .collect();
    if normalized == "title" {
        return Some(1);
    }
    let rest = normalized.strip_prefix("heading")?;
    let level = rest.parse::<u8>().ok()?;
    (1..=6).contains(&level).then_some(level)
}

fn docx_property_enabled(node: Option<&XmlNode>) -> bool {
    match node {
        None => false,
        Some(node) => match node.attr("val") {
            Some(value) => !matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "off" | "none"
            ),
            None => true,
        },
    }
}

fn parse_docx_run(run: &XmlNode, out: &mut Vec<Inline>) {
    let mut bold = false;
    let mut italic = false;
    let mut strike = false;
    if let Some(properties) = run.child("rPr") {
        bold = docx_property_enabled(properties.child("b"));
        italic = docx_property_enabled(properties.child("i"));
        strike = docx_property_enabled(properties.child("strike"))
            || docx_property_enabled(properties.child("dstrike"));
    }
    let mut run_inlines = Vec::new();
    for child in &run.children {
        match child.name.as_str() {
            "t" => push_inline(&mut run_inlines, Inline::Text(child.text_content())),
            "tab" => push_inline(&mut run_inlines, Inline::Text(" ".to_string())),
            "br" | "cr" => push_inline(&mut run_inlines, Inline::LineBreak),
            "noBreakHyphen" => push_inline(&mut run_inlines, Inline::Text("-".to_string())),
            _ => {}
        }
    }
    if run_inlines.is_empty() {
        return;
    }
    if strike {
        run_inlines = vec![Inline::Strikethrough(run_inlines)];
    }
    if italic {
        run_inlines = vec![Inline::Italic(run_inlines)];
    }
    if bold {
        run_inlines = vec![Inline::Bold(run_inlines)];
    }
    for inline in run_inlines {
        push_inline(out, inline);
    }
}

fn collect_docx_runs(node: &XmlNode, out: &mut Vec<Inline>) {
    for child in &node.children {
        match child.name.as_str() {
            "r" => parse_docx_run(child, out),
            "hyperlink" | "fldSimple" | "ins" | "smartTag" | "sdt" | "sdtContent" => {
                collect_docx_runs(child, out);
            }
            _ => {}
        }
    }
}

fn parse_docx_paragraph(paragraph: &XmlNode) -> Option<DocxParagraph> {
    let properties = paragraph.child("pPr");
    let style = properties
        .and_then(|props| props.child("pStyle"))
        .and_then(|style| style.attr("val"))
        .map(str::to_string);
    let is_list = properties.and_then(|props| props.child("numPr")).is_some();
    let mut inlines = Vec::new();
    collect_docx_runs(paragraph, &mut inlines);
    if !has_visible_content(&inlines) {
        return None;
    }
    Some(DocxParagraph {
        inlines,
        style,
        is_list,
    })
}

fn parse_docx_table(table: &XmlNode) -> Option<Block> {
    let mut rows = Vec::new();
    for row_node in table.children.iter().filter(|node| node.name == "tr") {
        let mut row = Vec::new();
        for cell_node in row_node.children.iter().filter(|node| node.name == "tc") {
            let mut cell_inlines = Vec::new();
            for paragraph in cell_node.children.iter().filter(|node| node.name == "p") {
                if let Some(parsed) = parse_docx_paragraph(paragraph) {
                    if !cell_inlines.is_empty() {
                        push_inline(&mut cell_inlines, Inline::LineBreak);
                    }
                    for inline in parsed.inlines {
                        push_inline(&mut cell_inlines, inline);
                    }
                }
            }
            row.push(cell_inlines);
        }
        if !row.is_empty() {
            rows.push(row);
        }
    }
    if rows.is_empty() {
        return None;
    }
    let headers = rows.remove(0);
    Some(Block::Table {
        headers,
        rows,
        header_spans: Vec::new(),
        row_spans: Vec::new(),
    })
}

fn flush_docx_list(blocks: &mut Vec<Block>, pending: &mut Option<(bool, Vec<Vec<Block>>)>) {
    if let Some((ordered, items)) = pending.take()
        && !items.is_empty()
    {
        blocks.push(Block::List {
            ordered,
            start: None,
            items,
        });
    }
}

/// Legacy hand-written DOCX parser, kept as a fallback for files `craft-docx`
/// cannot read.
fn parse_docx_legacy(bytes: &[u8]) -> Result<Document> {
    let mut archive = OfficeArchive::new(bytes)?;
    let xml = archive
        .read_xml("word/document.xml")?
        .ok_or_else(|| parse_error("DOCX is missing word/document.xml"))?;
    let document = xml
        .find_first("document")
        .ok_or_else(|| parse_error("DOCX document.xml has no document element"))?;
    let body = document
        .child("body")
        .ok_or_else(|| parse_error("DOCX document.xml has no body"))?;
    let mut blocks = Vec::new();
    let mut pending_list: Option<(bool, Vec<Vec<Block>>)> = None;
    for child in &body.children {
        match child.name.as_str() {
            "p" => {
                let Some(paragraph) = parse_docx_paragraph(child) else {
                    continue;
                };
                if paragraph.is_list {
                    let ordered = paragraph
                        .style
                        .as_deref()
                        .is_some_and(|style| style.to_ascii_lowercase().contains("number"));
                    let same_group = pending_list
                        .as_ref()
                        .is_some_and(|(pending_ordered, _)| *pending_ordered == ordered);
                    if !same_group {
                        flush_docx_list(&mut blocks, &mut pending_list);
                        pending_list = Some((ordered, Vec::new()));
                    }
                    if let Some((_, items)) = pending_list.as_mut() {
                        items.push(vec![Block::Paragraph(paragraph.inlines)]);
                    }
                } else {
                    flush_docx_list(&mut blocks, &mut pending_list);
                    if let Some(level) = paragraph
                        .style
                        .as_deref()
                        .and_then(heading_level_from_style)
                    {
                        blocks.push(Block::Heading {
                            level,
                            inlines: paragraph.inlines,
                        });
                    } else {
                        blocks.push(Block::Paragraph(paragraph.inlines));
                    }
                }
            }
            "tbl" => {
                flush_docx_list(&mut blocks, &mut pending_list);
                if let Some(table) = parse_docx_table(child) {
                    blocks.push(table);
                }
            }
            _ => {}
        }
    }
    flush_docx_list(&mut blocks, &mut pending_list);
    Ok(Document { blocks })
}

// ---------------------------------------------------------------------------
// DOCX via craft-docx (with legacy fallback)
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq)]
struct WordRunStyle {
    bold: bool,
    italic: bool,
    strike: bool,
    link: Option<String>,
}

fn flush_word_chunk(inlines: &mut Vec<Inline>, pending: &mut Option<(WordRunStyle, String)>) {
    let Some((style, text)) = pending.take() else {
        return;
    };
    if text.is_empty() {
        return;
    }
    let mut inner = vec![Inline::Text(text)];
    if style.strike {
        inner = vec![Inline::Strikethrough(inner)];
    }
    if style.italic {
        inner = vec![Inline::Italic(inner)];
    }
    if style.bold {
        inner = vec![Inline::Bold(inner)];
    }
    if let Some(url) = style.link {
        inner = vec![Inline::Link { text: inner, url }];
    }
    for inline in inner {
        push_inline(inlines, inline);
    }
}

fn push_word_char(
    inlines: &mut Vec<Inline>,
    pending: &mut Option<(WordRunStyle, String)>,
    style: WordRunStyle,
    ch: char,
) {
    if ch == '\n' || ch == '\u{000B}' || ch == '\u{000C}' || ch == '\u{000E}' {
        flush_word_chunk(inlines, pending);
        push_inline(inlines, Inline::LineBreak);
        return;
    }
    let ch = if ch == '\t' { ' ' } else { ch };
    let same_style = pending
        .as_ref()
        .is_some_and(|(pending_style, _)| *pending_style == style);
    if same_style {
        if let Some((_, text)) = pending.as_mut() {
            text.push(ch);
        }
    } else {
        flush_word_chunk(inlines, pending);
        *pending = Some((style, ch.to_string()));
    }
}

fn word_run_style(props: &WordCharProps) -> WordRunStyle {
    WordRunStyle {
        bold: props.bold == Some(true),
        italic: props.italic == Some(true),
        strike: props.strike == Some(true) || props.double_strike == Some(true),
        link: props.link.as_ref().filter(|link| !link.is_empty()).cloned(),
    }
}

/// Converts a wordmodel paragraph into IR inlines using runs, preserving line
/// breaks, inline field/equation text, and dropping tracked deletions and
/// drawings (images, shapes, text boxes).
fn word_paragraph_inlines(paragraph: &WordParagraph) -> Vec<Inline> {
    let mut inlines = Vec::new();
    let text = paragraph.text.as_str();
    if text.is_empty() {
        return inlines;
    }
    let mut pending: Option<(WordRunStyle, String)> = None;
    let mut run_index = 0usize;
    let mut run_end = paragraph
        .runs
        .first()
        .map(|run| run.len)
        .unwrap_or(text.len());
    let mut object_index = 0usize;
    for (byte_index, ch) in text.char_indices() {
        while run_index < paragraph.runs.len() && byte_index >= run_end {
            let previous_end = run_end;
            run_index += 1;
            run_end = paragraph
                .runs
                .get(run_index)
                .map(|run| previous_end.saturating_add(run.len))
                .unwrap_or(text.len());
        }
        let props = paragraph
            .runs
            .get(run_index)
            .map(|run| &run.props)
            .unwrap_or(&paragraph.mark);
        if ch == '\u{FFFC}' {
            let object = paragraph.objects.get(object_index);
            object_index += 1;
            if props.del.is_some() {
                continue;
            }
            if let Some(object) = object {
                let style = word_run_style(props);
                for object_ch in object.plain_text().chars() {
                    push_word_char(&mut inlines, &mut pending, style.clone(), object_ch);
                }
            }
            continue;
        }
        if props.del.is_some() {
            continue;
        }
        let style = word_run_style(props);
        push_word_char(&mut inlines, &mut pending, style, ch);
    }
    flush_word_chunk(&mut inlines, &mut pending);
    inlines
}

fn word_style_heading_level(doc: &WordDocument, style_id: Option<&str>) -> Option<u8> {
    let style_id = style_id?;
    let chain = doc.styles.chain(style_id);
    for style in chain.iter().rev() {
        if let Some(outline) = style.para.outline_level {
            if outline <= 5 {
                return Some(outline + 1);
            }
            if outline == 9 {
                return None;
            }
        }
    }
    for style in chain.iter().rev() {
        if let Some(level) =
            heading_level_from_style(&style.id).or_else(|| heading_level_from_style(&style.name))
        {
            return Some(level);
        }
    }
    heading_level_from_style(style_id)
}

fn word_heading_level(paragraph: &WordParagraph, doc: &WordDocument) -> Option<u8> {
    if let Some(outline) = paragraph.props.outline_level {
        return (outline <= 5).then_some(outline + 1);
    }
    word_style_heading_level(doc, paragraph.props.style.as_deref())
}

fn word_style_ordered_hint(paragraph: &WordParagraph, doc: &WordDocument) -> Option<bool> {
    let style_id = paragraph.props.style.as_deref()?;
    let mut names = vec![style_id.to_string()];
    if let Some(style) = doc.styles.find(style_id) {
        names.push(style.name.clone());
    }
    for name in names {
        let normalized: String = name
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .map(|ch| ch.to_ascii_lowercase())
            .collect();
        if normalized.contains("bullet") {
            return Some(false);
        }
        if normalized.contains("number") {
            return Some(true);
        }
    }
    None
}

fn word_numbering_ordered(doc: &WordDocument, num: u32, level: u8) -> Option<bool> {
    doc.numbering
        .level(num, level.min(8))
        .map(|level| !matches!(level.format, NumFormat::Bullet | NumFormat::None))
}

fn word_list_info(paragraph: &WordParagraph, doc: &WordDocument) -> Option<(bool, u8)> {
    let numbering = if let Some(numbering) = paragraph.props.numbering {
        if numbering.num == 0 {
            return None;
        }
        Some(numbering)
    } else {
        let style_id = paragraph.props.style.as_deref()?;
        doc.styles
            .chain(style_id)
            .iter()
            .rev()
            .find_map(|style| style.para.numbering)
            .filter(|numbering| numbering.num != 0)
    };
    if let Some(numbering) = numbering {
        let ordered = word_numbering_ordered(doc, numbering.num, numbering.level)
            .or_else(|| word_style_ordered_hint(paragraph, doc))
            .unwrap_or(false);
        return Some((ordered, numbering.level));
    }
    word_style_ordered_hint(paragraph, doc).map(|ordered| (ordered, 0))
}

fn word_cell_inlines(blocks: &WordBlocks, depth: usize) -> Vec<Inline> {
    let mut inlines = Vec::new();
    if depth > MAX_DOCX_CELL_TABLE_DEPTH {
        return inlines;
    }
    for block in blocks {
        match block.as_ref() {
            WordBlock::Para(paragraph) => {
                let para_inlines = word_paragraph_inlines(paragraph);
                if !has_visible_content(&para_inlines) {
                    continue;
                }
                if !inlines.is_empty() {
                    push_inline(&mut inlines, Inline::LineBreak);
                }
                for inline in para_inlines {
                    push_inline(&mut inlines, inline);
                }
            }
            WordBlock::Table(table) => {
                for row in &table.rows {
                    for cell in &row.cells {
                        let nested = word_cell_inlines(&cell.blocks, depth + 1);
                        if !has_visible_content(&nested) {
                            continue;
                        }
                        if !inlines.is_empty() {
                            push_inline(&mut inlines, Inline::LineBreak);
                        }
                        for inline in nested {
                            push_inline(&mut inlines, inline);
                        }
                    }
                }
            }
        }
    }
    inlines
}

fn word_table_block(table: &WordTable, budget: &mut usize) -> Option<Block> {
    let mut rows: Vec<(Vec<Vec<Inline>>, Vec<u16>)> = Vec::new();
    for row in &table.rows {
        if rows.len() >= MAX_DOCX_TABLE_ROWS || *budget == 0 {
            break;
        }
        let mut cells = Vec::new();
        let mut spans = Vec::new();
        for cell in &row.cells {
            if cells.len() >= MAX_DOCX_TABLE_COLUMNS {
                break;
            }
            // Vertical merges are not modelled in the IR: continuation cells stay
            // rectangular empty cells instead of repeating the merged content.
            let inlines = if cell.props.vmerge == VMerge::Continue {
                Vec::new()
            } else {
                word_cell_inlines(&cell.blocks, 0)
            };
            cells.push(inlines);
            spans.push(cell.props.span.clamp(1, 50) as u16);
        }
        if !cells.is_empty() {
            *budget -= 1;
            rows.push((cells, spans));
        }
    }
    while rows
        .last()
        .is_some_and(|(cells, _)| !cells.iter().any(|cell| has_visible_content(cell)))
    {
        rows.pop();
    }
    if rows.is_empty() {
        return None;
    }
    let columns = rows
        .iter()
        .map(|(_, spans)| spans.iter().map(|&span| usize::from(span)).sum::<usize>())
        .max()
        .unwrap_or(0);
    let first_row_header = table.rows.first().is_some_and(|row| row.props.header);
    let first_row_unit_spans = rows
        .first()
        .is_some_and(|(_, spans)| spans.iter().all(|&span| span == 1));
    let first_row_matches_columns = rows
        .first()
        .is_some_and(|(cells, _)| cells.len() == columns);
    // Word's real header flag (`w:tblHeader` → `RowProps::header`) decides
    // whether the first row is a header; a plain, full-width layout matching
    // the table columns is still required so merged section rows stay body rows.
    let use_header =
        first_row_header && first_row_unit_spans && first_row_matches_columns && columns > 0;
    if use_header {
        let (headers, header_spans) = rows.remove(0);
        let (row_cells, row_spans) = rows.into_iter().unzip();
        Some(Block::Table {
            headers,
            rows: row_cells,
            header_spans,
            row_spans,
        })
    } else {
        let (row_cells, row_spans) = rows.into_iter().unzip();
        Some(Block::Table {
            headers: Vec::new(),
            rows: row_cells,
            header_spans: Vec::new(),
            row_spans,
        })
    }
}

fn convert_word_document(word_doc: &WordDocument) -> Document {
    let mut blocks = Vec::new();
    let mut pending_list: Option<(bool, Vec<Vec<Block>>)> = None;
    let mut budget = MAX_DOCX_OUTPUT_BLOCKS;
    for block in &word_doc.body {
        if budget == 0 {
            break;
        }
        match block.as_ref() {
            WordBlock::Para(paragraph) => {
                let inlines = word_paragraph_inlines(paragraph);
                if !has_visible_content(&inlines) {
                    continue;
                }
                if paragraph.props.frame.is_some() {
                    // Floating/frame-positioned text (signature lines, side notes) is never a
                    // heading or list item even when its style carries an outline level.
                    flush_docx_list(&mut blocks, &mut pending_list);
                    budget -= 1;
                    blocks.push(Block::Paragraph(inlines));
                    continue;
                }
                if let Some((ordered, _level)) = word_list_info(paragraph, word_doc) {
                    let same_group = pending_list
                        .as_ref()
                        .is_some_and(|(pending_ordered, _)| *pending_ordered == ordered);
                    if !same_group {
                        flush_docx_list(&mut blocks, &mut pending_list);
                        pending_list = Some((ordered, Vec::new()));
                    }
                    budget -= 1;
                    if let Some((_, items)) = pending_list.as_mut() {
                        items.push(vec![Block::Paragraph(inlines)]);
                    }
                } else {
                    flush_docx_list(&mut blocks, &mut pending_list);
                    budget -= 1;
                    if let Some(level) = word_heading_level(paragraph, word_doc) {
                        blocks.push(Block::Heading { level, inlines });
                    } else {
                        blocks.push(Block::Paragraph(inlines));
                    }
                }
            }
            WordBlock::Table(table) => {
                flush_docx_list(&mut blocks, &mut pending_list);
                if let Some(table_block) = word_table_block(table, &mut budget) {
                    blocks.push(table_block);
                }
            }
        }
    }
    flush_docx_list(&mut blocks, &mut pending_list);
    Document { blocks }
}

/// Parses a DOCX archive into the shared document IR.
///
/// Uses `craft-docx` (the WordCraft OOXML reader) first, converting the
/// wordmodel document into the shared IR. If `craft-docx` cannot read the
/// package, the legacy hand-written parser is tried as a fallback. Images,
/// headers/footers, notes, and comments are not rendered; tracked deletions
/// are skipped. Horizontal cell spans are preserved, vertical merges are kept
/// as rectangular continuation cells, and frame-positioned paragraphs remain
/// normal paragraphs rather than headings. A first table row becomes the IR
/// table header only when Word's header-row flag (`w:tblHeader`, exposed as
/// `RowProps::header`) is set and the row has a plain full-width layout.
pub fn parse_docx(bytes: &[u8]) -> Result<Document> {
    match craft_docx::read(bytes) {
        Ok(word_doc) => Ok(convert_word_document(&word_doc)),
        Err(craft_error) => match parse_docx_legacy(bytes) {
            Ok(document) => Ok(document),
            Err(legacy_error) => Err(parse_error(format!(
                "DOCX could not be parsed (craft-docx: {craft_error}; legacy: {legacy_error})"
            ))),
        },
    }
}

// ---------------------------------------------------------------------------
// XLSX
// ---------------------------------------------------------------------------

fn resolve_zip_path(base_dir: &str, target: &str) -> String {
    let mut parts: Vec<&str> = if target.starts_with('/') {
        Vec::new()
    } else {
        base_dir
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect()
    };
    for segment in target.trim_start_matches('/').split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn collect_tag_text(node: &XmlNode, tag: &str, out: &mut String) {
    for child in &node.children {
        if child.name == tag {
            out.push_str(&child.text_content());
        } else {
            collect_tag_text(child, tag, out);
        }
    }
}

fn parse_shared_strings(xml: &XmlNode) -> Vec<String> {
    let Some(root) = xml.find_first("sst") else {
        return Vec::new();
    };
    root.children
        .iter()
        .filter(|node| node.name == "si")
        .map(|node| {
            let mut text = String::new();
            collect_tag_text(node, "t", &mut text);
            text
        })
        .collect()
}

fn column_index_from_reference(reference: &str) -> Option<usize> {
    let mut column = 0usize;
    let mut found = false;
    for ch in reference.chars() {
        if !ch.is_ascii_alphabetic() {
            break;
        }
        found = true;
        let digit = (ch.to_ascii_uppercase() as u8 - b'A') as usize + 1;
        column = column.saturating_mul(26).saturating_add(digit);
    }
    found.then(|| column.saturating_sub(1))
}

/// Built-in XLSX number format codes by `numFmtId` (en-US spelling).
const XLSX_BUILTIN_FORMATS: [(u32, &str); 36] = [
    (0, "General"),
    (1, "0"),
    (2, "0.00"),
    (3, "#,##0"),
    (4, "#,##0.00"),
    (5, "\"$\"#,##0_);\\(\"$\"#,##0\\)"),
    (6, "\"$\"#,##0_);[Red]\\(\"$\"#,##0\\)"),
    (7, "\"$\"#,##0.00_);\\(\"$\"#,##0.00\\)"),
    (8, "\"$\"#,##0.00_);[Red]\\(\"$\"#,##0.00\\)"),
    (9, "0%"),
    (10, "0.00%"),
    (11, "0.00E+00"),
    (12, "# ?/?"),
    (13, "# ??/??"),
    (14, "m/d/yyyy"),
    (15, "d-mmm-yy"),
    (16, "d-mmm"),
    (17, "mmm-yy"),
    (18, "h:mm AM/PM"),
    (19, "h:mm:ss AM/PM"),
    (20, "h:mm"),
    (21, "h:mm:ss"),
    (22, "m/d/yyyy h:mm"),
    (37, "#,##0 ;(#,##0)"),
    (38, "#,##0 ;[Red](#,##0)"),
    (39, "#,##0.00;(#,##0.00)"),
    (40, "#,##0.00;[Red](#,##0.00)"),
    (41, "_(* #,##0_);_(* \\(#,##0\\);_(* \"-\"_);_(@_)"),
    (
        42,
        "_(\"$\"* #,##0_);_(\"$\"* \\(#,##0\\);_(\"$\"* \"-\"_);_(@_)",
    ),
    (43, "_(* #,##0.00_);_(* \\(#,##0.00\\);_(* \"-\"??_);_(@_)"),
    (
        44,
        "_(\"$\"* #,##0.00_);_(\"$\"* \\(#,##0.00\\);_(\"$\"* \"-\"??_);_(@_)",
    ),
    (45, "mm:ss"),
    (46, "[h]:mm:ss"),
    (47, "mmss.0"),
    (48, "##0.0E+0"),
    (49, "@"),
];

fn xlsx_builtin_format(id: u32) -> &'static str {
    XLSX_BUILTIN_FORMATS
        .iter()
        .find(|(builtin_id, _)| *builtin_id == id)
        .map(|(_, code)| *code)
        .unwrap_or("General")
}

/// Number-format resolution for XLSX cells: cell style index -> format code -> parsed format.
#[derive(Default)]
struct XlsxStyles {
    style_codes: Vec<String>,
    parsed_formats: HashMap<String, NumberFormat>,
}

impl XlsxStyles {
    fn format_code(&self, style_index: usize) -> &str {
        self.style_codes
            .get(style_index)
            .map(String::as_str)
            .unwrap_or("General")
    }

    fn format_for_style(&mut self, style_index: usize) -> NumberFormat {
        let code = self.format_code(style_index).to_string();
        if let Some(format) = self.parsed_formats.get(&code) {
            return format.clone();
        }
        let format = NumberFormat::parse(&code);
        self.parsed_formats.insert(code, format.clone());
        format
    }
}

fn parse_xlsx_styles(xml: &XmlNode) -> XlsxStyles {
    let root = xml.find_first("styleSheet").unwrap_or(xml);
    let mut custom_formats: HashMap<u32, String> = HashMap::new();
    if let Some(num_fmts) = root.find_first("numFmts") {
        for num_fmt in num_fmts
            .children
            .iter()
            .filter(|node| node.name == "numFmt")
        {
            let Some(id) = num_fmt
                .attr("numFmtId")
                .and_then(|value| value.trim().parse::<u32>().ok())
            else {
                continue;
            };
            let Some(code) = num_fmt.attr("formatCode") else {
                continue;
            };
            custom_formats.insert(id, code.to_string());
        }
    }
    let mut style_codes = Vec::new();
    if let Some(cell_xfs) = root.find_first("cellXfs") {
        for xf in cell_xfs.children.iter().filter(|node| node.name == "xf") {
            let num_fmt_id = xf
                .attr("numFmtId")
                .and_then(|value| value.trim().parse::<u32>().ok())
                .unwrap_or(0);
            let code = custom_formats
                .get(&num_fmt_id)
                .cloned()
                .unwrap_or_else(|| xlsx_builtin_format(num_fmt_id).to_string());
            style_codes.push(code);
        }
    }
    XlsxStyles {
        style_codes,
        parsed_formats: HashMap::new(),
    }
}

fn xlsx_date_system(workbook: &XmlNode) -> DateSystem {
    let is_1904 = workbook
        .child("workbookPr")
        .and_then(|properties| properties.attr("date1904"))
        .is_some_and(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "true" | "on"
            )
        });
    if is_1904 {
        DateSystem::D1904
    } else {
        DateSystem::D1900
    }
}

fn xlsx_style_index(cell: &XmlNode) -> usize {
    cell.attr("s")
        .and_then(|value| value.trim().parse::<usize>().ok())
        .unwrap_or(0)
}

fn xlsx_formula_text(cell: &XmlNode) -> Option<String> {
    let formula = cell.child("f")?;
    let text = formula.text_content();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let capped: String = trimmed.chars().take(MAX_FORMULA_DISPLAY_CHARS).collect();
    Some(format!("={capped}"))
}

fn parse_xlsx_cell_text(
    cell: &XmlNode,
    shared_strings: &[String],
    styles: &mut XlsxStyles,
    date_system: DateSystem,
    region: &Region,
) -> String {
    let cell_type = cell.attr("t").unwrap_or("");
    let raw_value = cell
        .child("v")
        .map(XmlNode::text_content)
        .unwrap_or_default();
    if raw_value.trim().is_empty()
        && let Some(formula) = xlsx_formula_text(cell)
    {
        return formula;
    }
    match cell_type {
        "inlineStr" => {
            let mut text = String::new();
            if let Some(inline) = cell.child("is") {
                collect_tag_text(inline, "t", &mut text);
            }
            text
        }
        "s" => raw_value
            .trim()
            .parse::<usize>()
            .ok()
            .and_then(|index| shared_strings.get(index).cloned())
            .unwrap_or_default(),
        "b" => match cell.child("v").map(XmlNode::text_content) {
            Some(raw) => {
                let trimmed = raw.trim();
                let value = trimmed == "1" || trimmed.eq_ignore_ascii_case("true");
                let format = styles.format_for_style(xlsx_style_index(cell));
                let formatted = format_value_in(&Value::Bool(value), &format, date_system, region);
                if formatted.text.is_empty() {
                    if value {
                        "TRUE".to_string()
                    } else {
                        "FALSE".to_string()
                    }
                } else {
                    formatted.text
                }
            }
            None => String::new(),
        },
        "str" | "e" | "d" => raw_value,
        _ => {
            let trimmed = raw_value.trim();
            match trimmed.parse::<f64>() {
                Ok(number) if number.is_finite() => {
                    let format = styles.format_for_style(xlsx_style_index(cell));
                    let formatted =
                        format_value_in(&Value::Number(number), &format, date_system, region);
                    if formatted.text.is_empty() {
                        raw_value
                    } else {
                        formatted.text
                    }
                }
                _ => raw_value,
            }
        }
    }
}

fn parse_xlsx_rows(
    worksheet: &XmlNode,
    shared_strings: &[String],
    styles: &mut XlsxStyles,
    date_system: DateSystem,
    region: &Region,
) -> Vec<Vec<Vec<Inline>>> {
    let Some(sheet_data) = worksheet.find_first("sheetData") else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    for row_node in sheet_data.children.iter().filter(|node| node.name == "row") {
        if rows.len() >= MAX_SHEET_ROWS {
            break;
        }
        let mut row: Vec<Vec<Inline>> = Vec::new();
        let mut next_column = 0usize;
        for cell in row_node.children.iter().filter(|node| node.name == "c") {
            let column = cell
                .attr("r")
                .and_then(column_index_from_reference)
                .unwrap_or(next_column);
            next_column = column.saturating_add(1);
            if column >= MAX_SHEET_COLUMNS {
                continue;
            }
            let value = parse_xlsx_cell_text(cell, shared_strings, styles, date_system, region);
            if row.len() <= column {
                row.resize(column + 1, Vec::new());
            }
            row[column] = if value.is_empty() {
                Vec::new()
            } else {
                vec![Inline::Text(value)]
            };
        }
        while row.last().is_some_and(|cell| cell.is_empty()) {
            row.pop();
        }
        rows.push(row);
    }
    while rows
        .last()
        .is_some_and(|row| row.iter().all(|cell| cell.is_empty()))
    {
        rows.pop();
    }
    while rows
        .first()
        .is_some_and(|row| row.iter().all(|cell| cell.is_empty()))
    {
        rows.remove(0);
    }
    rows
}

/// Parses an XLSX workbook into the shared document IR (one heading + table
/// per sheet, capped at 500 rows and 50 columns per sheet) using en-US
/// regional number/date display conventions.
pub fn parse_xlsx(bytes: &[u8]) -> Result<Document> {
    parse_xlsx_with_region(bytes, &gridcraft_core::region::EN_US)
}

/// Parses an XLSX workbook into the shared document IR, formatting numbers, dates, times and
/// currency with `region` (decimal/group separators, month and weekday names, AM/PM, and the
/// region's system short date for built-in formats 14 and 22).
///
/// Reads the package with GridCraft's XLSX reader, evaluates every formula with GridCraft's
/// calculation engine and converts the recalculated workbook to the shared IR. If GridCraft
/// cannot read or convert the package, the legacy hand-written parser is used as a fallback.
pub fn parse_xlsx_with_region(bytes: &[u8], region: &Region) -> Result<Document> {
    match parse_xlsx_gridcraft(bytes, region) {
        Ok(document) => Ok(document),
        Err(_) => parse_xlsx_legacy(bytes, region),
    }
}

fn parse_xlsx_gridcraft(bytes: &[u8], region: &Region) -> Result<Document> {
    let functions = gridcraft_xlsx::FunctionInfo {
        is_builtin: |name| gridcraft_functions::lookup(name).is_some(),
        is_scalar_arg: |name, index| {
            gridcraft_functions::lookup(name).is_some_and(|spec| spec.is_scalar_arg(index))
        },
    };
    let (mut workbook, report) = gridcraft_xlsx::read_xlsx_with(bytes, functions)
        .map_err(|err| parse_error(format!("XLSX read failed: {err}")))?;
    let sheet_read_failed = report.warnings.iter().any(|warning| {
        warning.starts_with("the workbook has no worksheets")
            || (warning.starts_with("sheet \"")
                && (warning.contains("could not be read") || warning.contains("has no part")))
    });
    if sheet_read_failed {
        return Err(parse_error("XLSX worksheets could not be read"));
    }
    let mut calc = Calc::new();
    calc.recalc_all(&mut workbook);
    convert_gridcraft_workbook(&workbook, region)
}

fn convert_gridcraft_workbook(
    workbook: &gridcraft_model::Workbook,
    region: &Region,
) -> Result<Document> {
    if workbook.sheets.is_empty() {
        return Err(parse_error("XLSX workbook contains no sheets"));
    }
    let date_system = workbook.date_system;
    let mut formats: HashMap<String, NumberFormat> = HashMap::new();
    let mut blocks = Vec::new();
    for sheet in workbook.sheets.iter().take(MAX_XLSX_SHEETS) {
        let mut rows =
            gridcraft_sheet_rows(sheet, &workbook.styles, date_system, region, &mut formats);
        blocks.push(Block::Heading {
            level: 2,
            inlines: vec![Inline::Text(sheet.name.clone())],
        });
        if !rows.is_empty() {
            let headers = rows.remove(0);
            blocks.push(Block::Table {
                headers,
                rows,
                header_spans: Vec::new(),
                row_spans: Vec::new(),
            });
        }
    }
    Ok(Document { blocks })
}

fn gridcraft_sheet_rows(
    sheet: &Sheet,
    styles: &StyleTable,
    date_system: DateSystem,
    region: &Region,
    formats: &mut HashMap<String, NumberFormat>,
) -> Vec<Vec<Vec<Inline>>> {
    let mut rows: Vec<Vec<Vec<Inline>>> = Vec::new();
    let mut first_row: Option<u32> = None;
    for (at, cell) in sheet.cells.iter() {
        let column = at.col as usize;
        if column >= MAX_SHEET_COLUMNS {
            continue;
        }
        let code = styles.get(cell.style).num_fmt.as_str();
        let format = match formats.get(code) {
            Some(format) => format.clone(),
            None => {
                let parsed = NumberFormat::parse(code);
                formats.insert(code.to_string(), parsed.clone());
                parsed
            }
        };
        let text = gridcraft_cell_text(&cell.value, &format, date_system, region);
        if text.is_empty() {
            continue;
        }
        let base_row = match first_row {
            Some(row) => row,
            None => {
                first_row = Some(at.row);
                at.row
            }
        };
        let row_offset = at.row.saturating_sub(base_row) as usize;
        if row_offset >= MAX_SHEET_ROWS {
            break;
        }
        if rows.len() <= row_offset {
            rows.resize(row_offset + 1, Vec::new());
        }
        let row = &mut rows[row_offset];
        if row.len() <= column {
            row.resize(column + 1, Vec::new());
        }
        row[column] = vec![Inline::Text(text)];
    }
    while rows
        .last()
        .is_some_and(|row| row.iter().all(|cell| cell.is_empty()))
    {
        rows.pop();
    }
    while rows
        .first()
        .is_some_and(|row| row.iter().all(|cell| cell.is_empty()))
    {
        rows.remove(0);
    }
    rows
}

fn gridcraft_cell_text(
    value: &Value,
    format: &NumberFormat,
    date_system: DateSystem,
    region: &Region,
) -> String {
    let formatted = format_value_in(value, format, date_system, region).text;
    if !formatted.is_empty() || matches!(value, Value::Empty) {
        return formatted;
    }
    match value {
        Value::Bool(true) => "TRUE".to_string(),
        Value::Bool(false) => "FALSE".to_string(),
        Value::Error(error) => error.as_str().to_string(),
        Value::Text(text) => text.to_string(),
        Value::Number(number) if !number.is_finite() => String::new(),
        _ => value.display(),
    }
}

/// Legacy hand-written XLSX parser, kept as a fallback for files GridCraft cannot read.
fn parse_xlsx_legacy(bytes: &[u8], region: &Region) -> Result<Document> {
    let mut archive = OfficeArchive::new(bytes)?;
    let workbook_xml = archive
        .read_xml("xl/workbook.xml")?
        .ok_or_else(|| parse_error("XLSX is missing xl/workbook.xml"))?;
    let rels_xml = archive
        .read_xml("xl/_rels/workbook.xml.rels")?
        .ok_or_else(|| parse_error("XLSX is missing workbook relationships"))?;
    let workbook = workbook_xml
        .find_first("workbook")
        .ok_or_else(|| parse_error("XLSX workbook.xml has no workbook element"))?;
    let sheets_node = workbook
        .child("sheets")
        .ok_or_else(|| parse_error("XLSX workbook has no sheets"))?;
    let relationships = rels_xml
        .find_first("Relationships")
        .ok_or_else(|| parse_error("XLSX relationships part has no root"))?;
    let mut targets: HashMap<String, String> = HashMap::new();
    for relationship in relationships
        .children
        .iter()
        .filter(|node| node.name == "Relationship")
    {
        if let (Some(id), Some(target)) = (relationship.attr("Id"), relationship.attr("Target")) {
            targets.insert(id.to_string(), resolve_zip_path("xl", target));
        }
    }
    let mut sheets = Vec::new();
    for sheet in sheets_node
        .children
        .iter()
        .filter(|node| node.name == "sheet")
    {
        let name = sheet.attr("name").unwrap_or("").to_string();
        let relation_id = sheet
            .attr("id")
            .ok_or_else(|| parse_error("XLSX sheet has no relationship id"))?;
        let target = targets
            .get(relation_id)
            .cloned()
            .ok_or_else(|| parse_error("XLSX sheet relationship target not found"))?;
        sheets.push((name, target));
    }
    if sheets.is_empty() {
        return Err(parse_error("XLSX workbook contains no sheets"));
    }
    let shared_strings = match archive.read_xml("xl/sharedStrings.xml")? {
        Some(xml) => parse_shared_strings(&xml),
        None => Vec::new(),
    };
    let date_system = xlsx_date_system(workbook);
    let mut styles = match archive.read_xml("xl/styles.xml")? {
        Some(xml) => parse_xlsx_styles(&xml),
        None => XlsxStyles::default(),
    };
    let mut blocks = Vec::new();
    for (name, target) in sheets {
        let sheet_xml = archive
            .read_xml(&target)?
            .ok_or_else(|| parse_error(format!("XLSX is missing worksheet {target}")))?;
        let worksheet = sheet_xml
            .find_first("worksheet")
            .ok_or_else(|| parse_error("XLSX worksheet part has no worksheet element"))?;
        let mut rows =
            parse_xlsx_rows(worksheet, &shared_strings, &mut styles, date_system, region);
        blocks.push(Block::Heading {
            level: 2,
            inlines: vec![Inline::Text(name)],
        });
        if !rows.is_empty() {
            let headers = rows.remove(0);
            blocks.push(Block::Table {
                headers,
                rows,
                header_spans: Vec::new(),
                row_spans: Vec::new(),
            });
        }
    }
    Ok(Document { blocks })
}

// ---------------------------------------------------------------------------
// PPTX
// ---------------------------------------------------------------------------

fn pptx_bool_attr(node: &XmlNode, name: &str) -> bool {
    node.attr(name).is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "on"
        )
    })
}

fn parse_pptx_run(run: &XmlNode, out: &mut Vec<Inline>) {
    let mut bold = false;
    let mut italic = false;
    if let Some(properties) = run.child("rPr") {
        bold = pptx_bool_attr(properties, "b");
        italic = pptx_bool_attr(properties, "i");
    }
    let mut run_inlines = Vec::new();
    for child in &run.children {
        match child.name.as_str() {
            "t" => push_inline(&mut run_inlines, Inline::Text(child.text_content())),
            "br" => push_inline(&mut run_inlines, Inline::LineBreak),
            "tab" => push_inline(&mut run_inlines, Inline::Text(" ".to_string())),
            _ => {}
        }
    }
    if run_inlines.is_empty() {
        return;
    }
    if italic {
        run_inlines = vec![Inline::Italic(run_inlines)];
    }
    if bold {
        run_inlines = vec![Inline::Bold(run_inlines)];
    }
    for inline in run_inlines {
        push_inline(out, inline);
    }
}

fn parse_pptx_paragraph(paragraph: &XmlNode) -> Vec<Inline> {
    let mut inlines = Vec::new();
    for child in &paragraph.children {
        match child.name.as_str() {
            "r" => parse_pptx_run(child, &mut inlines),
            "br" => push_inline(&mut inlines, Inline::LineBreak),
            _ => {}
        }
    }
    inlines
}

fn collect_pptx_paragraphs(node: &XmlNode, out: &mut Vec<Vec<Inline>>) {
    for child in &node.children {
        if child.name == "p" {
            out.push(parse_pptx_paragraph(child));
        } else {
            collect_pptx_paragraphs(child, out);
        }
    }
}

/// Legacy hand-written PPTX parser, kept as a fallback for files `craft-pptx`
/// cannot read. Slides are ordered numerically; the first non-empty paragraph
/// on a slide becomes a level-2 heading and remaining paragraphs become
/// paragraphs.
fn parse_pptx_legacy(bytes: &[u8]) -> Result<Document> {
    let mut archive = OfficeArchive::new(bytes)?;
    let slides = archive.slide_entries()?;
    if slides.is_empty() {
        return Err(parse_error("PPTX contains no slides"));
    }
    let mut blocks = Vec::new();
    for (number, name) in slides {
        let xml = archive
            .read_xml(&name)?
            .ok_or_else(|| parse_error(format!("PPTX is missing slide {name}")))?;
        let mut paragraphs = Vec::new();
        collect_pptx_paragraphs(&xml, &mut paragraphs);
        let mut content: Vec<Vec<Inline>> = paragraphs
            .into_iter()
            .filter(|paragraph| has_visible_content(paragraph))
            .collect();
        if content.is_empty() {
            blocks.push(Block::Heading {
                level: 2,
                inlines: vec![Inline::Text(format!("Slide {number}"))],
            });
            continue;
        }
        let first = content.remove(0);
        blocks.push(Block::Heading {
            level: 2,
            inlines: first,
        });
        for paragraph in content {
            blocks.push(Block::Paragraph(paragraph));
        }
    }
    Ok(Document { blocks })
}

// ---------------------------------------------------------------------------
// PPTX via craft-pptx (with legacy fallback)
// ---------------------------------------------------------------------------

enum PptxSlideItem<'a> {
    Text {
        paragraphs: Vec<Vec<Inline>>,
        is_title: bool,
    },
    Table(&'a PptxTable),
}

fn pptx_run_style(props: &PptxRunProps) -> WordRunStyle {
    WordRunStyle {
        bold: props.bold == Some(true),
        italic: props.italic == Some(true),
        strike: matches!(props.strike, Some(PptxStrike::Single | PptxStrike::Double)),
        link: props.link.as_ref().and_then(|link| match &link.action {
            PptxAction::Url { url } if !url.is_empty() => Some(url.clone()),
            _ => None,
        }),
    }
}

fn pptx_paragraph_inlines(paragraph: &PptxParagraph) -> Vec<Inline> {
    let mut inlines = Vec::new();
    let mut pending: Option<(WordRunStyle, String)> = None;
    for run in &paragraph.runs {
        let style = pptx_run_style(&run.props);
        for ch in run.content().chars() {
            push_word_char(&mut inlines, &mut pending, style.clone(), ch);
        }
    }
    flush_word_chunk(&mut inlines, &mut pending);
    inlines
}

fn pptx_text_paragraphs(text: &PptxTextBody) -> Vec<Vec<Inline>> {
    text.paragraphs
        .iter()
        .map(pptx_paragraph_inlines)
        .filter(|inlines| has_visible_content(inlines))
        .collect()
}

fn collect_pptx_shapes<'a>(
    shapes: &'a [PptxShape],
    items: &mut Vec<PptxSlideItem<'a>>,
    depth: usize,
    remaining_shapes: &mut usize,
) {
    if depth > MAX_PPTX_GROUP_DEPTH {
        return;
    }
    for shape in shapes {
        if *remaining_shapes == 0 {
            return;
        }
        *remaining_shapes -= 1;
        if shape.hidden {
            continue;
        }
        match &shape.kind {
            PptxShapeKind::Table(table) => items.push(PptxSlideItem::Table(table)),
            PptxShapeKind::Group { children, .. } => {
                collect_pptx_shapes(children, items, depth + 1, remaining_shapes);
            }
            _ => {
                if matches!(
                    shape.ph_type(),
                    Some(PhType::Date | PhType::Footer | PhType::SlideNum | PhType::Header)
                ) {
                    continue;
                }
                if let Some(text) = &shape.text {
                    let paragraphs = pptx_text_paragraphs(text);
                    if !paragraphs.is_empty() {
                        let is_title =
                            matches!(shape.ph_type(), Some(PhType::Title | PhType::CtrTitle));
                        items.push(PptxSlideItem::Text {
                            paragraphs,
                            is_title,
                        });
                    }
                }
            }
        }
    }
}

fn pptx_cell_inlines(text: &PptxTextBody) -> Vec<Inline> {
    let mut inlines = Vec::new();
    for paragraph in &text.paragraphs {
        let para_inlines = pptx_paragraph_inlines(paragraph);
        if !has_visible_content(&para_inlines) {
            continue;
        }
        if !inlines.is_empty() {
            push_inline(&mut inlines, Inline::LineBreak);
        }
        for inline in para_inlines {
            push_inline(&mut inlines, inline);
        }
    }
    inlines
}

fn pptx_table_block(table: &PptxTable, budget: &mut usize) -> Option<Block> {
    let mut rows = Vec::new();
    for row in &table.rows {
        if rows.len() >= MAX_PPTX_TABLE_ROWS || *budget == 0 {
            break;
        }
        let mut cells = Vec::new();
        for cell in &row.cells {
            if cells.len() >= MAX_PPTX_TABLE_COLUMNS {
                break;
            }
            cells.push(pptx_cell_inlines(&cell.text));
        }
        if !cells.is_empty() {
            *budget -= 1;
            rows.push(cells);
        }
    }
    if rows.is_empty() {
        return None;
    }
    let headers = rows.remove(0);
    Some(Block::Table {
        headers,
        rows,
        header_spans: Vec::new(),
        row_spans: Vec::new(),
    })
}

fn convert_pptx_presentation(presentation: &PptxPresentation) -> Document {
    let mut blocks = Vec::new();
    let mut output_budget = MAX_PPTX_OUTPUT_UNITS;
    for (slide_index, slide) in presentation.slides.iter().enumerate() {
        if slide_index >= MAX_PPTX_SLIDES || output_budget == 0 {
            break;
        }
        let slide_number = slide_index + 1;
        let mut remaining_shapes = MAX_PPTX_SHAPES_PER_SLIDE;
        let mut items = Vec::new();
        collect_pptx_shapes(&slide.shapes, &mut items, 0, &mut remaining_shapes);

        let title_index = items
            .iter()
            .position(|item| matches!(item, PptxSlideItem::Text { is_title: true, .. }))
            .or_else(|| {
                items
                    .iter()
                    .position(|item| matches!(item, PptxSlideItem::Text { .. }))
            });

        let mut heading_emitted = false;
        if let Some(index) = title_index
            && let PptxSlideItem::Text { paragraphs, .. } = &items[index]
            && let Some((first, rest)) = paragraphs.split_first()
        {
            output_budget = output_budget.saturating_sub(1);
            blocks.push(Block::Heading {
                level: 2,
                inlines: first.clone(),
            });
            heading_emitted = true;
            for paragraph in rest {
                if output_budget == 0 {
                    break;
                }
                output_budget -= 1;
                blocks.push(Block::Paragraph(paragraph.clone()));
            }
        }
        if !heading_emitted {
            output_budget = output_budget.saturating_sub(1);
            blocks.push(Block::Heading {
                level: 2,
                inlines: vec![Inline::Text(format!("Slide {slide_number}"))],
            });
        }
        for (index, item) in items.iter().enumerate() {
            if Some(index) == title_index || output_budget == 0 {
                continue;
            }
            match item {
                PptxSlideItem::Text { paragraphs, .. } => {
                    for paragraph in paragraphs {
                        if output_budget == 0 {
                            break;
                        }
                        output_budget -= 1;
                        blocks.push(Block::Paragraph(paragraph.clone()));
                    }
                }
                PptxSlideItem::Table(table) => {
                    if let Some(table_block) = pptx_table_block(table, &mut output_budget) {
                        blocks.push(table_block);
                    }
                }
            }
        }
    }
    Document { blocks }
}

/// Parses a PPTX presentation into the shared document IR.
///
/// Uses `craft-pptx` first and converts the presentation model into the shared
/// IR. If `craft-pptx` cannot read the package, the legacy hand-written parser
/// is tried as a fallback. Each slide gets a level-2 heading (preferring a
/// title placeholder, else the first text body, else `Slide N`), remaining
/// text bodies become paragraphs, and tables become table blocks. Images,
/// charts, diagrams, notes, animations, transitions, and empty placeholders
/// are ignored; shapes inherit only their own text (no placeholder text
/// inheritance is resolved).
pub fn parse_pptx(bytes: &[u8]) -> Result<Document> {
    let craft_result = craft_pptx::import(bytes, &PptxPlain)
        .map_err(|error| error.to_string())
        .and_then(|presentation| {
            if presentation.slides.is_empty() {
                Err("PPTX contains no slides".to_string())
            } else {
                Ok(presentation)
            }
        });
    match craft_result {
        Ok(presentation) => Ok(convert_pptx_presentation(&presentation)),
        Err(craft_error) => match parse_pptx_legacy(bytes) {
            Ok(document) => Ok(document),
            Err(legacy_error) => Err(parse_error(format!(
                "PPTX could not be parsed (craft-pptx: {craft_error}; legacy: {legacy_error})"
            ))),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_references_convert_to_zero_based_indices() {
        assert_eq!(column_index_from_reference("A1"), Some(0));
        assert_eq!(column_index_from_reference("C5"), Some(2));
        assert_eq!(column_index_from_reference("AA10"), Some(26));
        assert_eq!(column_index_from_reference("12"), None);
    }

    #[test]
    fn zip_paths_resolve_relative_and_absolute_targets() {
        assert_eq!(
            resolve_zip_path("xl", "worksheets/sheet1.xml"),
            "xl/worksheets/sheet1.xml"
        );
        assert_eq!(
            resolve_zip_path("xl", "/xl/worksheets/sheet2.xml"),
            "xl/worksheets/sheet2.xml"
        );
        assert_eq!(
            resolve_zip_path("xl/worksheets", "../sharedStrings.xml"),
            "xl/sharedStrings.xml"
        );
    }

    #[test]
    fn heading_styles_map_to_levels() {
        assert_eq!(heading_level_from_style("Title"), Some(1));
        assert_eq!(heading_level_from_style("Heading 3"), Some(3));
        assert_eq!(heading_level_from_style("heading6"), Some(6));
        assert_eq!(heading_level_from_style("Heading 7"), None);
        assert_eq!(heading_level_from_style("Normal"), None);
    }
}
