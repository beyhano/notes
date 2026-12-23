//! PDF export for the shared document IR.
//!
//! Layouts headings, paragraphs, lists, code blocks, quotes, tables, images
//! (as alt placeholders), and thematic breaks onto A4 pages, then writes a
//! PDF with subsetted Noto Sans fonts (Regular/Bold/Italic/BoldItalic and
//! Noto Sans Mono for code) embedded as Type0/Identity-H fonts with ToUnicode
//! CMaps. No external tools are required.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::{Cursor, Write as _};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use craft_pptx::table::Row as PptxRow;
use craft_pptx::text::{
    Action as PptxAction, Align as PptxAlign, Anchor as PptxAnchor, BodyProps as PptxBodyProps,
    Hyperlink as PptxHyperlink, ParaProps as PptxParaProps, RunKind as PptxRunKind,
    Spacing as PptxSpacing, Strike as PptxStrike,
};
use craft_pptx::{
    Cell as PptxCell, ColorRef as PptxColorRef, Defaults as _, Fill as PptxFill, LayoutId,
    Paragraph as PptxParagraph, PhType, Placeholder as PptxPlaceholder, Plain as PptxPlain,
    Presentation as PptxPresentation, Rgba as PptxRgba, Run as PptxRun, RunProps as PptxRunProps,
    Shape as PptxShape, ShapeId as PptxShapeId, ShapeKind as PptxShapeKind, Slide as PptxSlide,
    SlideId, Table as PptxTable, TextBody as PptxTextBody, Xfrm as PptxXfrm,
};
use craft_wordmodel::props::{Border, Borders, LineSpacing, RowProps, TableProps, Underline};
use craft_wordmodel::{
    Block as WordBlock, Cell, CharProps, Document as WordDocument, InlineObject, ParaProps,
    Paragraph, Rgb, Row, Table, TextColor, para_block,
};
use flate2::Compression;
use flate2::write::ZlibEncoder;
use lopdf::{Dictionary, Document as LopdfDocument, Object, ObjectId, Stream, dictionary};
use png::Transformations;
use subsetter::GlyphRemapper;
use ttf_parser::{Face, GlyphId};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::document::{Block, Document, Inline, plain_text};
use crate::error::{CoreError, Result};
use crate::pdf_edit::{
    FontDescriptorMetrics, build_glyph_hex, build_to_unicode_cmap, build_width_array,
    font_descriptor_metrics, format_pdf_number, map_glyph, pdf_utf16_string,
};

fn table_span(spans: &[u16], index: usize) -> usize {
    spans
        .get(index)
        .copied()
        .map(|span| usize::from(span.max(1)))
        .unwrap_or(1)
}

fn table_row_columns(cells: usize, spans: &[u16]) -> usize {
    (0..cells).map(|index| table_span(spans, index)).sum()
}

fn table_columns(
    headers: &[Vec<Inline>],
    header_spans: &[u16],
    rows: &[Vec<Vec<Inline>>],
    row_spans: &[Vec<u16>],
) -> usize {
    let header_columns = table_row_columns(headers.len(), header_spans);
    rows.iter()
        .enumerate()
        .map(|(row_index, row)| {
            let spans = row_spans.get(row_index).map(Vec::as_slice).unwrap_or(&[]);
            table_row_columns(row.len(), spans)
        })
        .max()
        .unwrap_or(0)
        .max(header_columns)
}

/// Places a row's cells on the column grid as `(cell_index, start_column, span)`,
/// appending `None` padding cells for uncovered columns.
fn table_row_cells(
    cell_count: usize,
    spans: &[u16],
    columns: usize,
) -> Vec<(Option<usize>, usize, usize)> {
    let mut cells = Vec::new();
    let mut column = 0usize;
    for index in 0..cell_count {
        if column >= columns {
            break;
        }
        let span = table_span(spans, index).min(columns - column);
        cells.push((Some(index), column, span));
        column += span;
    }
    while column < columns {
        cells.push((None, column, 1));
        column += 1;
    }
    cells
}

const FONT_REGULAR_BYTES: &[u8] = include_bytes!("../assets/fonts/NotoSans-Regular.ttf");
const FONT_BOLD_BYTES: &[u8] = include_bytes!("../assets/fonts/NotoSans-Bold.ttf");
const FONT_ITALIC_BYTES: &[u8] = include_bytes!("../assets/fonts/NotoSans-Italic.ttf");
const FONT_BOLD_ITALIC_BYTES: &[u8] = include_bytes!("../assets/fonts/NotoSans-BoldItalic.ttf");
const FONT_MONO_BYTES: &[u8] = include_bytes!("../assets/fonts/NotoSansMono-Regular.ttf");

const PAGE_WIDTH: f32 = 595.28;
const PAGE_HEIGHT: f32 = 841.89;
const MARGIN: f32 = 56.0;
const CONTENT_WIDTH: f32 = PAGE_WIDTH - 2.0 * MARGIN;
const CONTENT_BOTTOM: f32 = PAGE_HEIGHT - MARGIN;
const MAX_PAGES: usize = 2000;
const MAX_BLOCKS: usize = 100_000;
const MAX_TEXT_CHARS: usize = 200_000;
const MAX_CODE_CHARS: usize = 200_000;
const MAX_CODE_LINES: usize = 5_000;
const MAX_NESTING_DEPTH: usize = 16;
const MAX_TABLE_COLUMNS: usize = 12;
const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024;
const MAX_IMAGE_PIXELS: u64 = 16_000_000;
const MAX_IMAGES: usize = 256;
const PAGE_NUMBER_SIZE: f32 = 9.5;
const PAGE_NUMBER_BASELINE_FROM_BOTTOM: f32 = 30.0;

const TEXT_COLOR: (f32, f32, f32) = (0.10, 0.10, 0.12);
const HEADING_COLOR: (f32, f32, f32) = (0.05, 0.07, 0.11);
const LINK_COLOR: (f32, f32, f32) = (0.05, 0.25, 0.65);
const MUTED_COLOR: (f32, f32, f32) = (0.42, 0.44, 0.48);
const CODE_COLOR: (f32, f32, f32) = (0.12, 0.12, 0.16);
const CODE_BG: (f32, f32, f32) = (0.95, 0.95, 0.96);
const TABLE_HEADER_BG: (f32, f32, f32) = (0.92, 0.93, 0.96);
const TABLE_BORDER: (f32, f32, f32) = (0.68, 0.70, 0.74);
const QUOTE_BAR: (f32, f32, f32) = (0.70, 0.74, 0.80);
const RULE_COLOR: (f32, f32, f32) = (0.75, 0.76, 0.78);

/// Options controlling PDF export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportOptions {
    /// Directory used to resolve relative local image paths. When `None`,
    /// images are rendered as placeholders.
    pub base_dir: Option<PathBuf>,
    /// Whether to draw a `page / total` footer on every page.
    pub page_numbers: bool,
}

impl Default for ExportOptions {
    fn default() -> Self {
        Self {
            base_dir: None,
            page_numbers: true,
        }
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

fn lopdf_error(error: lopdf::Error) -> CoreError {
    match error {
        lopdf::Error::IO(error) => CoreError::Io(error),
        other => parse_error(format!("PDF error: {other}")),
    }
}

fn has_url_scheme(src: &str) -> bool {
    if src.starts_with("//") {
        return true;
    }
    let Some(colon) = src.find(':') else {
        return false;
    };
    let slash = src.find(['/', '\\']).unwrap_or(usize::MAX);
    if colon > slash {
        return false;
    }
    let prefix = &src[..colon];
    let mut chars = prefix.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && chars.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
}

fn validate_relative_image_path(src: &str) -> Option<PathBuf> {
    let trimmed = src.trim();
    if trimmed.is_empty() || trimmed.len() > 4096 {
        return None;
    }
    if has_url_scheme(trimmed) || trimmed.starts_with("//") || trimmed.contains('\\') {
        return None;
    }
    let path = Path::new(trimmed);
    let mut relative = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => relative.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if relative.as_os_str().is_empty() {
        return None;
    }
    Some(relative)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ImageColorSpace {
    Rgb,
    Gray,
    Cmyk,
}

impl ImageColorSpace {
    fn name(self) -> &'static [u8] {
        match self {
            Self::Rgb => b"DeviceRGB",
            Self::Gray => b"DeviceGray",
            Self::Cmyk => b"DeviceCMYK",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ImageFilter {
    Flate,
    Dct,
}

impl ImageFilter {
    fn name(self) -> &'static [u8] {
        match self {
            Self::Flate => b"FlateDecode",
            Self::Dct => b"DCTDecode",
        }
    }
}

struct ExportImage {
    width: u32,
    height: u32,
    color_space: ImageColorSpace,
    filter: ImageFilter,
    data: Vec<u8>,
    invert_cmyk: bool,
}

fn compress_zlib(data: &[u8]) -> Option<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).ok()?;
    encoder.finish().ok()
}

fn decode_png(bytes: &[u8]) -> Option<ExportImage> {
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let (width, height) = reader.info().size();
    if width == 0 || height == 0 {
        return None;
    }
    let pixels = u64::from(width).checked_mul(u64::from(height))?;
    if pixels > MAX_IMAGE_PIXELS {
        return None;
    }
    let pixel_count = usize::try_from(pixels).ok()?;
    let buffer_size = reader.output_buffer_size()?;
    let mut buffer = vec![0u8; buffer_size];
    let info = reader.next_frame(&mut buffer).ok()?;
    if info.width != width || info.height != height || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    let data = &buffer[..info.buffer_size()];
    let mut rgb = Vec::with_capacity(pixel_count.checked_mul(3)?);
    match info.color_type {
        png::ColorType::Rgb => {
            if data.len() < pixel_count.checked_mul(3)? {
                return None;
            }
            rgb.extend_from_slice(&data[..pixel_count * 3]);
        }
        png::ColorType::Rgba => {
            if data.len() < pixel_count.checked_mul(4)? {
                return None;
            }
            for chunk in data.as_chunks::<4>().0 {
                let alpha = u32::from(chunk[3]);
                let blend = |channel: u8| -> u8 {
                    let value = u32::from(channel) * alpha + 255 * (255 - alpha);
                    ((value + 127) / 255) as u8
                };
                rgb.push(blend(chunk[0]));
                rgb.push(blend(chunk[1]));
                rgb.push(blend(chunk[2]));
            }
        }
        png::ColorType::Grayscale => {
            if data.len() < pixel_count {
                return None;
            }
            for &value in &data[..pixel_count] {
                rgb.extend_from_slice(&[value, value, value]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            if data.len() < pixel_count.checked_mul(2)? {
                return None;
            }
            for chunk in data.as_chunks::<2>().0 {
                let alpha = u32::from(chunk[1]);
                let value = ((u32::from(chunk[0]) * alpha + 255 * (255 - alpha) + 127) / 255) as u8;
                rgb.extend_from_slice(&[value, value, value]);
            }
        }
        png::ColorType::Indexed => return None,
    }
    if rgb.len() != pixel_count.checked_mul(3)? {
        return None;
    }
    let compressed = compress_zlib(&rgb)?;
    Some(ExportImage {
        width,
        height,
        color_space: ImageColorSpace::Rgb,
        filter: ImageFilter::Flate,
        data: compressed,
        invert_cmyk: false,
    })
}

struct JpegInfo {
    width: u32,
    height: u32,
    components: u8,
}

fn parse_jpeg_info(bytes: &[u8]) -> Option<JpegInfo> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let has_eoi = bytes.windows(2).rev().any(|pair| pair == [0xFF, 0xD9]);
    if !has_eoi {
        return None;
    }
    let mut index = 2usize;
    let mut found_sof = None;
    let mut found_sos = false;
    while index + 1 < bytes.len() {
        if bytes[index] != 0xFF {
            index += 1;
            continue;
        }
        while index < bytes.len() && bytes[index] == 0xFF {
            index += 1;
        }
        if index >= bytes.len() {
            break;
        }
        let marker = bytes[index];
        index += 1;
        if marker == 0xD9 {
            break;
        }
        if marker == 0xDA {
            found_sos = true;
            break;
        }
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            continue;
        }
        if index + 2 > bytes.len() {
            return None;
        }
        let length = usize::from(u16::from_be_bytes([bytes[index], bytes[index + 1]]));
        if length < 2 || index + length > bytes.len() {
            return None;
        }
        let segment = &bytes[index + 2..index + length];
        if matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        ) {
            if segment.len() < 6 {
                return None;
            }
            let precision = segment[0];
            let height = u32::from(u16::from_be_bytes([segment[1], segment[2]]));
            let width = u32::from(u16::from_be_bytes([segment[3], segment[4]]));
            let components = segment[5];
            if precision != 8 || width == 0 || height == 0 || !matches!(components, 1 | 3 | 4) {
                return None;
            }
            found_sof = Some(JpegInfo {
                width,
                height,
                components,
            });
        }
        index += length;
    }
    let info = found_sof?;
    if !found_sos {
        return None;
    }
    let pixels = u64::from(info.width).checked_mul(u64::from(info.height))?;
    if pixels > MAX_IMAGE_PIXELS {
        return None;
    }
    Some(info)
}

fn decode_jpeg(bytes: &[u8]) -> Option<ExportImage> {
    let info = parse_jpeg_info(bytes)?;
    let color_space = match info.components {
        1 => ImageColorSpace::Gray,
        3 => ImageColorSpace::Rgb,
        4 => ImageColorSpace::Cmyk,
        _ => return None,
    };
    Some(ExportImage {
        width: info.width,
        height: info.height,
        color_space,
        filter: ImageFilter::Dct,
        data: bytes.to_vec(),
        invert_cmyk: info.components == 4,
    })
}

fn load_image(base_dir: &Path, relative: &Path, canonical: &Path) -> Option<ExportImage> {
    let base_canonical = fs::canonicalize(base_dir).ok()?;
    if !canonical.starts_with(&base_canonical) {
        return None;
    }
    let metadata = fs::metadata(canonical).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_IMAGE_BYTES {
        return None;
    }
    let bytes = fs::read(canonical).ok()?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_IMAGE_BYTES {
        return None;
    }
    let extension = relative
        .extension()
        .and_then(|extension| extension.to_str())?
        .to_ascii_lowercase();
    match extension.as_str() {
        "png" => decode_png(&bytes),
        "jpg" | "jpeg" => decode_jpeg(&bytes),
        _ => None,
    }
}

struct ImageRegistry {
    base_dir: Option<PathBuf>,
    cache: BTreeMap<String, Option<usize>>,
    images: Vec<ExportImage>,
}

impl ImageRegistry {
    fn new(base_dir: Option<PathBuf>) -> Self {
        Self {
            base_dir,
            cache: BTreeMap::new(),
            images: Vec::new(),
        }
    }

    fn resolve(&mut self, src: &str) -> Option<usize> {
        let base_dir = self.base_dir.as_ref()?.clone();
        let relative = validate_relative_image_path(src)?;
        let joined = base_dir.join(&relative);
        let Ok(canonical) = fs::canonicalize(&joined) else {
            self.cache
                .insert(joined.to_string_lossy().into_owned(), None);
            return None;
        };
        let key = canonical.to_string_lossy().into_owned();
        if let Some(cached) = self.cache.get(&key) {
            return *cached;
        }
        if self.images.len() >= MAX_IMAGES {
            self.cache.insert(key, None);
            return None;
        }
        let result = match load_image(&base_dir, &relative, &canonical) {
            Some(image) => {
                let id = self.images.len();
                self.images.push(image);
                Some(id)
            }
            None => None,
        };
        self.cache.insert(key, result);
        result
    }

    fn dimensions(&self, id: usize) -> Option<(u32, u32)> {
        self.images.get(id).map(|image| (image.width, image.height))
    }
}

#[derive(Clone, Debug)]
struct LinkAnnotation {
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    url: String,
}

fn is_allowed_link(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    let rest = if let Some(rest) = lower.strip_prefix("https://") {
        rest
    } else if let Some(rest) = lower.strip_prefix("http://") {
        rest
    } else if let Some(rest) = lower.strip_prefix("mailto:") {
        rest
    } else {
        return false;
    };
    !rest.trim().is_empty()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum FaceKind {
    Regular,
    Bold,
    Italic,
    BoldItalic,
    Mono,
}

impl FaceKind {
    fn bytes(self) -> &'static [u8] {
        match self {
            Self::Regular => FONT_REGULAR_BYTES,
            Self::Bold => FONT_BOLD_BYTES,
            Self::Italic => FONT_ITALIC_BYTES,
            Self::BoldItalic => FONT_BOLD_ITALIC_BYTES,
            Self::Mono => FONT_MONO_BYTES,
        }
    }
}

struct ExportFonts {
    regular: Face<'static>,
    bold: Face<'static>,
    italic: Face<'static>,
    bold_italic: Face<'static>,
    mono: Face<'static>,
}

impl ExportFonts {
    fn new() -> Result<Self> {
        let parse = |bytes: &'static [u8], name: &str| {
            Face::parse(bytes, 0)
                .map_err(|err| parse_error(format!("could not parse {name} font: {err}")))
        };
        Ok(Self {
            regular: parse(FONT_REGULAR_BYTES, "Noto Sans Regular")?,
            bold: parse(FONT_BOLD_BYTES, "Noto Sans Bold")?,
            italic: parse(FONT_ITALIC_BYTES, "Noto Sans Italic")?,
            bold_italic: parse(FONT_BOLD_ITALIC_BYTES, "Noto Sans Bold Italic")?,
            mono: parse(FONT_MONO_BYTES, "Noto Sans Mono Regular")?,
        })
    }

    fn face(&self, kind: FaceKind) -> &Face<'static> {
        match kind {
            FaceKind::Regular => &self.regular,
            FaceKind::Bold => &self.bold,
            FaceKind::Italic => &self.italic,
            FaceKind::BoldItalic => &self.bold_italic,
            FaceKind::Mono => &self.mono,
        }
    }

    fn glyph_id(&self, kind: FaceKind, ch: char) -> u16 {
        let face = self.face(kind);
        face.glyph_index(ch)
            .map(|glyph| glyph.0)
            .unwrap_or_else(|| face.glyph_index('?').map(|glyph| glyph.0).unwrap_or(0))
    }

    fn char_width(&self, kind: FaceKind, size: f32, ch: char) -> f32 {
        let face = self.face(kind);
        let units_per_em = f64::from(face.units_per_em().max(1));
        let glyph = GlyphId(self.glyph_id(kind, ch));
        let advance = face
            .glyph_hor_advance(glyph)
            .map(f64::from)
            .unwrap_or(units_per_em * 0.5);
        ((advance / units_per_em) as f32) * size
    }

    fn text_width(&self, kind: FaceKind, size: f32, text: &str) -> f32 {
        text.chars()
            .map(|ch| {
                if ch == '\n' || ch == '\r' {
                    0.0
                } else {
                    self.char_width(kind, size, ch)
                }
            })
            .sum()
    }
}

#[derive(Clone)]
struct StyledSpan {
    text: String,
    face: FaceKind,
    size: f32,
    color: (f32, f32, f32),
    strike: bool,
    url: Option<String>,
}

#[derive(Clone, Copy, Default)]
struct InlineStyle {
    bold: bool,
    italic: bool,
    strike: bool,
    code: bool,
    link: bool,
}

enum Piece {
    Span(StyledSpan, bool),
    Break,
}

enum Token {
    Word(Vec<StyledSpan>),
    Space(StyledSpan),
    Break,
}

fn sanitize_text(text: &str, keep_newlines: bool, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    for ch in text.chars() {
        if count >= max_chars {
            break;
        }
        let ch = match ch {
            '\r' => continue,
            '\n' if keep_newlines => '\n',
            '\n' | '\t' => ' ',
            c if c.is_control() => continue,
            c => c,
        };
        out.push(ch);
        count += 1;
    }
    out
}

fn sanitize_code(text: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0usize;
    for ch in text.chars() {
        if count >= max_chars {
            break;
        }
        match ch {
            '\r' => continue,
            '\n' => {
                out.push('\n');
                count += 1;
            }
            '\t' => {
                for _ in 0..4 {
                    if count >= max_chars {
                        break;
                    }
                    out.push(' ');
                    count += 1;
                }
            }
            c if c.is_control() => continue,
            c => {
                out.push(c);
                count += 1;
            }
        }
    }
    out
}

fn effective_face(style: &InlineStyle) -> FaceKind {
    if style.code {
        return FaceKind::Mono;
    }
    match (style.bold, style.italic) {
        (true, true) => FaceKind::BoldItalic,
        (true, false) => FaceKind::Bold,
        (false, true) => FaceKind::Italic,
        (false, false) => FaceKind::Regular,
    }
}

fn push_text_pieces(
    text: &str,
    style: &InlineStyle,
    base_size: f32,
    base_color: (f32, f32, f32),
    link_url: Option<&str>,
    pieces: &mut Vec<Piece>,
    remaining: &mut usize,
) {
    let face = effective_face(style);
    let size = if style.code {
        base_size * 0.92
    } else {
        base_size
    };
    let color = if style.link { LINK_COLOR } else { base_color };
    let url = if style.link {
        link_url.map(|value| value.trim().to_string())
    } else {
        None
    };
    let mut chunk = String::new();
    let mut chunk_space = false;
    let mut started = false;
    let push_chunk = |chunk: &mut String, chunk_space: bool, pieces: &mut Vec<Piece>| {
        if chunk.is_empty() {
            return;
        }
        if chunk_space {
            let already_space = pieces
                .iter()
                .next_back()
                .is_some_and(|piece| matches!(piece, Piece::Span(_, true)));
            if !already_space {
                pieces.push(Piece::Span(
                    StyledSpan {
                        text: " ".to_string(),
                        face,
                        size,
                        color,
                        strike: style.strike,
                        url: url.clone(),
                    },
                    true,
                ));
            }
        } else {
            pieces.push(Piece::Span(
                StyledSpan {
                    text: std::mem::take(chunk),
                    face,
                    size,
                    color,
                    strike: style.strike,
                    url: url.clone(),
                },
                false,
            ));
        }
        chunk.clear();
    };
    for ch in text.chars() {
        if *remaining == 0 {
            break;
        }
        if ch.is_control() && ch != '\n' && ch != '\r' && ch != '\t' {
            continue;
        }
        let is_space = ch.is_whitespace();
        let normalized = if is_space { ' ' } else { ch };
        if !started {
            started = true;
            chunk_space = is_space;
            chunk.push(normalized);
            *remaining -= 1;
        } else if is_space == chunk_space {
            chunk.push(normalized);
            *remaining -= 1;
        } else {
            push_chunk(&mut chunk, chunk_space, pieces);
            chunk_space = is_space;
            chunk.push(normalized);
            *remaining -= 1;
        }
    }
    push_chunk(&mut chunk, chunk_space, pieces);
}

fn collect_pieces(
    inlines: &[Inline],
    style: InlineStyle,
    base_size: f32,
    base_color: (f32, f32, f32),
    link_url: Option<&str>,
    pieces: &mut Vec<Piece>,
    remaining: &mut usize,
) {
    for inline in inlines {
        if *remaining == 0 {
            break;
        }
        match inline {
            Inline::Text(text) => push_text_pieces(
                text, &style, base_size, base_color, link_url, pieces, remaining,
            ),
            Inline::Bold(children) => {
                let mut nested = style;
                nested.bold = true;
                collect_pieces(
                    children, nested, base_size, base_color, link_url, pieces, remaining,
                );
            }
            Inline::Italic(children) => {
                let mut nested = style;
                nested.italic = true;
                collect_pieces(
                    children, nested, base_size, base_color, link_url, pieces, remaining,
                );
            }
            Inline::Strikethrough(children) => {
                let mut nested = style;
                nested.strike = true;
                collect_pieces(
                    children, nested, base_size, base_color, link_url, pieces, remaining,
                );
            }
            Inline::Code(text) => {
                let mut nested = style;
                nested.code = true;
                push_text_pieces(
                    text, &nested, base_size, base_color, link_url, pieces, remaining,
                );
            }
            Inline::Link { text, url } => {
                let mut nested = style;
                nested.link = true;
                collect_pieces(
                    text,
                    nested,
                    base_size,
                    base_color,
                    Some(url.as_str()),
                    pieces,
                    remaining,
                );
            }
            Inline::Image { alt, .. } => {
                let placeholder = if alt.trim().is_empty() {
                    "[Image]".to_string()
                } else {
                    format!("[Image: {}]", alt.trim())
                };
                let mut nested = style;
                nested.link = false;
                push_text_pieces(
                    &placeholder,
                    &nested,
                    base_size,
                    MUTED_COLOR,
                    None,
                    pieces,
                    remaining,
                );
            }
            Inline::LineBreak => pieces.push(Piece::Break),
        }
    }
}

fn pieces_to_tokens(pieces: Vec<Piece>) -> Vec<Token> {
    let mut tokens: Vec<Token> = Vec::new();
    for piece in pieces {
        match piece {
            Piece::Break => tokens.push(Token::Break),
            Piece::Span(span, true) => {
                if !matches!(
                    tokens.last(),
                    Some(Token::Space(_)) | None | Some(Token::Break)
                ) {
                    tokens.push(Token::Space(span));
                }
            }
            Piece::Span(span, false) => {
                if let Some(Token::Word(segments)) = tokens.last_mut() {
                    if let Some(last) = segments.last_mut()
                        && last.face == span.face
                        && last.size == span.size
                        && last.color == span.color
                        && last.strike == span.strike
                        && last.url == span.url
                    {
                        last.text.push_str(&span.text);
                    } else {
                        segments.push(span);
                    }
                } else {
                    tokens.push(Token::Word(vec![span]));
                }
            }
        }
    }
    tokens
}

fn merge_spans(spans: Vec<StyledSpan>) -> Vec<StyledSpan> {
    let mut out: Vec<StyledSpan> = Vec::new();
    for span in spans {
        if span.text.is_empty() {
            continue;
        }
        if let Some(last) = out.last_mut()
            && last.face == span.face
            && last.size == span.size
            && last.color == span.color
            && last.strike == span.strike
            && last.url == span.url
        {
            last.text.push_str(&span.text);
        } else {
            out.push(span);
        }
    }
    out
}

fn append_char_to_line(line: &mut Vec<StyledSpan>, template: &StyledSpan, ch: char) {
    if let Some(last) = line.last_mut()
        && last.face == template.face
        && last.size == template.size
        && last.color == template.color
        && last.strike == template.strike
        && last.url == template.url
    {
        last.text.push(ch);
    } else {
        line.push(StyledSpan {
            text: ch.to_string(),
            face: template.face,
            size: template.size,
            color: template.color,
            strike: template.strike,
            url: template.url.clone(),
        });
    }
}

fn flush_line(line: &mut Vec<StyledSpan>, line_width: &mut f32, lines: &mut Vec<Vec<StyledSpan>>) {
    lines.push(merge_spans(std::mem::take(line)));
    *line_width = 0.0;
}

fn wrap_long_word(
    segments: Vec<StyledSpan>,
    max_width: f32,
    fonts: &ExportFonts,
    lines: &mut Vec<Vec<StyledSpan>>,
    line: &mut Vec<StyledSpan>,
    line_width: &mut f32,
) {
    for segment in segments {
        for ch in segment.text.chars() {
            let width = fonts.char_width(segment.face, segment.size, ch);
            if !line.is_empty() && *line_width + width > max_width {
                flush_line(line, line_width, lines);
            }
            append_char_to_line(line, &segment, ch);
            *line_width += width;
        }
    }
}

fn layout_inline_lines(
    inlines: &[Inline],
    base_size: f32,
    bold: bool,
    max_width: f32,
    base_color: (f32, f32, f32),
    fonts: &ExportFonts,
    remaining: &mut usize,
) -> Vec<Vec<StyledSpan>> {
    let style = InlineStyle {
        bold,
        ..Default::default()
    };
    let mut pieces = Vec::new();
    collect_pieces(
        inlines,
        style,
        base_size,
        base_color,
        None,
        &mut pieces,
        remaining,
    );
    let tokens = pieces_to_tokens(pieces);
    let max_width = max_width.max(12.0);
    let mut lines: Vec<Vec<StyledSpan>> = Vec::new();
    let mut line: Vec<StyledSpan> = Vec::new();
    let mut line_width = 0.0f32;
    let mut pending_space: Option<StyledSpan> = None;

    for token in tokens {
        match token {
            Token::Break => {
                flush_line(&mut line, &mut line_width, &mut lines);
                pending_space = None;
            }
            Token::Space(span) => {
                if !line.is_empty() {
                    pending_space = Some(span);
                }
            }
            Token::Word(segments) => {
                let word_width: f32 = segments
                    .iter()
                    .map(|span| fonts.text_width(span.face, span.size, &span.text))
                    .sum();
                let space_width = pending_space
                    .as_ref()
                    .map(|span| fonts.text_width(span.face, span.size, " "))
                    .unwrap_or(0.0);
                if !line.is_empty() && line_width + space_width + word_width > max_width {
                    flush_line(&mut line, &mut line_width, &mut lines);
                    pending_space = None;
                }
                if word_width > max_width {
                    if !line.is_empty() {
                        flush_line(&mut line, &mut line_width, &mut lines);
                    }
                    wrap_long_word(
                        segments,
                        max_width,
                        fonts,
                        &mut lines,
                        &mut line,
                        &mut line_width,
                    );
                    pending_space = None;
                } else {
                    if !line.is_empty()
                        && let Some(space) = pending_space.take()
                    {
                        line_width += fonts.text_width(space.face, space.size, " ");
                        line.push(space);
                    } else {
                        pending_space = None;
                    }
                    line_width += word_width;
                    line.extend(segments);
                }
            }
        }
    }
    if !line.is_empty() {
        flush_line(&mut line, &mut line_width, &mut lines);
    }
    lines
}

enum InlineSegment<'a> {
    Text(&'a [Inline]),
    Image { alt: &'a str, src: &'a str },
}

fn split_inline_segments(inlines: &[Inline]) -> Vec<InlineSegment<'_>> {
    let mut segments = Vec::new();
    let mut start = 0usize;
    for (index, inline) in inlines.iter().enumerate() {
        if let Inline::Image { alt, src } = inline {
            if start < index {
                segments.push(InlineSegment::Text(&inlines[start..index]));
            }
            segments.push(InlineSegment::Image {
                alt: alt.as_str(),
                src: src.as_str(),
            });
            start = index + 1;
        }
    }
    if start < inlines.len() {
        segments.push(InlineSegment::Text(&inlines[start..]));
    }
    segments
}

fn image_placeholder(alt: &str) -> String {
    if alt.trim().is_empty() {
        "[Image]".to_string()
    } else {
        format!("[Image: {}]", alt.trim())
    }
}

enum Op {
    Text {
        x: f32,
        baseline: f32,
        text: String,
        face: FaceKind,
        size: f32,
        color: (f32, f32, f32),
        strike: bool,
    },
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill: Option<(f32, f32, f32)>,
        stroke: Option<((f32, f32, f32), f32)>,
    },
    Line {
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        color: (f32, f32, f32),
        width: f32,
    },
    Image {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        image: usize,
    },
}

struct PdfTableRowCell {
    start: usize,
    span: usize,
    lines: Vec<Vec<StyledSpan>>,
}

struct LayoutBuilder<'a> {
    fonts: &'a ExportFonts,
    pages: Vec<Vec<Op>>,
    links: Vec<Vec<LinkAnnotation>>,
    images: ImageRegistry,
    y: f32,
    block_budget: usize,
    page_limit_hit: bool,
    quote_bars: Vec<f32>,
}

impl<'a> LayoutBuilder<'a> {
    fn new(fonts: &'a ExportFonts, base_dir: Option<PathBuf>) -> Self {
        Self {
            fonts,
            pages: vec![Vec::new()],
            links: vec![Vec::new()],
            images: ImageRegistry::new(base_dir),
            y: MARGIN,
            block_budget: MAX_BLOCKS,
            page_limit_hit: false,
            quote_bars: Vec::new(),
        }
    }

    fn new_page(&mut self) {
        if self.pages.len() >= MAX_PAGES {
            self.page_limit_hit = true;
            return;
        }
        self.pages.push(Vec::new());
        self.links.push(Vec::new());
        self.y = MARGIN;
    }

    fn ensure_space(&mut self, height: f32) {
        if self.page_limit_hit {
            return;
        }
        if self.y + height > CONTENT_BOTTOM && self.y > MARGIN + 0.01 {
            self.new_page();
        }
    }

    fn draw_quote_bars(&mut self, y: f32, height: f32) {
        let bars = self.quote_bars.clone();
        let Some(page) = self.pages.last_mut() else {
            return;
        };
        for x in bars {
            page.push(Op::Rect {
                x,
                y,
                w: 2.5,
                h: height,
                fill: Some(QUOTE_BAR),
                stroke: None,
            });
        }
    }

    fn emit_span_at(
        &mut self,
        span: &StyledSpan,
        x: f32,
        baseline: f32,
        line_top: f32,
        line_bottom: f32,
    ) -> f32 {
        if span.text.is_empty() {
            return 0.0;
        }
        let width = self.fonts.text_width(span.face, span.size, &span.text);
        if let Some(page) = self.pages.last_mut() {
            page.push(Op::Text {
                x,
                baseline,
                text: span.text.clone(),
                face: span.face,
                size: span.size,
                color: span.color,
                strike: span.strike,
            });
        }
        if width > 0.0
            && let Some(url) = &span.url
            && is_allowed_link(url)
            && let Some(page_links) = self.links.last_mut()
        {
            page_links.push(LinkAnnotation {
                x1: x,
                y1: line_top,
                x2: x + width,
                y2: line_bottom,
                url: url.clone(),
            });
        }
        width
    }

    fn emit_spans_at(
        &mut self,
        spans: &[StyledSpan],
        x: f32,
        baseline: f32,
        line_top: f32,
        line_bottom: f32,
    ) -> f32 {
        let mut cursor = x;
        for span in spans {
            cursor += self.emit_span_at(span, cursor, baseline, line_top, line_bottom);
        }
        cursor - x
    }

    fn emit_line(&mut self, spans: &[StyledSpan], x: f32, line_height: f32) -> f32 {
        self.draw_quote_bars(self.y, line_height);
        let baseline = self.y + line_height * 0.80;
        self.emit_spans_at(spans, x, baseline, self.y, self.y + line_height)
    }

    fn layout_paragraph_run(
        &mut self,
        inlines: &[Inline],
        indent: f32,
        base_size: f32,
        line_height: f32,
        base_color: (f32, f32, f32),
        bold: bool,
    ) {
        let max_width = (CONTENT_WIDTH - indent).max(20.0);
        let mut remaining = MAX_TEXT_CHARS;
        let lines = layout_inline_lines(
            inlines,
            base_size,
            bold,
            max_width,
            base_color,
            self.fonts,
            &mut remaining,
        );
        if lines.is_empty() {
            return;
        }
        for line in &lines {
            if self.page_limit_hit {
                break;
            }
            self.ensure_space(line_height);
            if self.page_limit_hit {
                break;
            }
            self.emit_line(line, MARGIN + indent, line_height);
            self.y += line_height;
        }
    }

    fn layout_paragraph(
        &mut self,
        inlines: &[Inline],
        indent: f32,
        base_size: f32,
        line_height: f32,
        base_color: (f32, f32, f32),
        bold: bool,
    ) {
        for segment in split_inline_segments(inlines) {
            if self.page_limit_hit {
                break;
            }
            match segment {
                InlineSegment::Text(run) => {
                    self.layout_paragraph_run(run, indent, base_size, line_height, base_color, bold)
                }
                InlineSegment::Image { alt, src } => {
                    if !self.layout_block_image(src, indent) {
                        let placeholder = [Inline::Text(image_placeholder(alt))];
                        self.layout_paragraph_run(
                            &placeholder,
                            indent,
                            10.0,
                            14.0,
                            MUTED_COLOR,
                            false,
                        );
                    }
                }
            }
        }
    }

    fn layout_heading(&mut self, level: u8, inlines: &[Inline], indent: f32) {
        let level = level.clamp(1, 6);
        let sizes = [22.0f32, 18.0, 15.0, 13.0, 12.0, 11.0];
        let size = sizes[usize::from(level - 1)];
        let line_height = size * 1.25;
        let spacing_before = match level {
            1 => 12.0,
            2 => 10.0,
            3 => 8.0,
            _ => 6.0,
        };
        let spacing_after = 5.0;
        let max_width = (CONTENT_WIDTH - indent).max(20.0);
        let mut started = false;
        for segment in split_inline_segments(inlines) {
            if self.page_limit_hit {
                break;
            }
            match segment {
                InlineSegment::Text(run) => {
                    let mut remaining = MAX_TEXT_CHARS;
                    let lines = layout_inline_lines(
                        run,
                        size,
                        true,
                        max_width,
                        HEADING_COLOR,
                        self.fonts,
                        &mut remaining,
                    );
                    if lines.is_empty() {
                        continue;
                    }
                    if !started {
                        started = true;
                        if self.y > MARGIN + 0.01 {
                            self.ensure_space(spacing_before + line_height);
                            self.y += spacing_before;
                        } else {
                            self.ensure_space(line_height);
                        }
                    }
                    for line in &lines {
                        if self.page_limit_hit {
                            break;
                        }
                        self.ensure_space(line_height);
                        if self.page_limit_hit {
                            break;
                        }
                        self.emit_line(line, MARGIN + indent, line_height);
                        self.y += line_height;
                    }
                }
                InlineSegment::Image { alt, src } => {
                    if !started {
                        started = true;
                        if self.y > MARGIN + 0.01 {
                            self.ensure_space(spacing_before);
                            self.y += spacing_before;
                        }
                    }
                    if !self.layout_block_image(src, indent) {
                        let placeholder = [Inline::Text(image_placeholder(alt))];
                        let mut remaining = MAX_TEXT_CHARS;
                        let lines = layout_inline_lines(
                            &placeholder,
                            size,
                            true,
                            max_width,
                            MUTED_COLOR,
                            self.fonts,
                            &mut remaining,
                        );
                        for line in &lines {
                            if self.page_limit_hit {
                                break;
                            }
                            self.ensure_space(line_height);
                            if self.page_limit_hit {
                                break;
                            }
                            self.emit_line(line, MARGIN + indent, line_height);
                            self.y += line_height;
                        }
                    }
                }
            }
        }
        if started {
            self.y += spacing_after;
        }
    }

    fn layout_code_block(&mut self, lang: Option<&str>, code: &str, indent: f32) {
        let sanitized = sanitize_code(code, MAX_CODE_CHARS);
        if sanitized.trim().is_empty() && sanitized.is_empty() {
            return;
        }
        let face = FaceKind::Mono;
        let size = 9.0f32;
        let line_height = 12.5f32;
        let pad = 6.0f32;
        let max_width = (CONTENT_WIDTH - indent - 2.0 * pad).max(24.0);
        let mut lines: Vec<String> = Vec::new();
        for raw_line in sanitized.split('\n').take(MAX_CODE_LINES) {
            if raw_line.is_empty() {
                lines.push(String::new());
                continue;
            }
            let mut current = String::new();
            let mut current_width = 0.0f32;
            for ch in raw_line.chars() {
                let width = self.fonts.char_width(face, size, ch);
                if !current.is_empty() && current_width + width > max_width {
                    lines.push(std::mem::take(&mut current));
                    current_width = 0.0;
                }
                current.push(ch);
                current_width += width;
            }
            if !current.is_empty() {
                lines.push(current);
            }
        }
        if lines.is_empty() {
            return;
        }
        if self.y > MARGIN + 0.01 {
            self.y += 4.0;
        }
        for line in &lines {
            if self.page_limit_hit {
                break;
            }
            self.ensure_space(line_height);
            if self.page_limit_hit {
                break;
            }
            self.draw_quote_bars(self.y, line_height);
            if let Some(page) = self.pages.last_mut() {
                page.push(Op::Rect {
                    x: MARGIN + indent,
                    y: self.y,
                    w: CONTENT_WIDTH - indent,
                    h: line_height,
                    fill: Some(CODE_BG),
                    stroke: None,
                });
            }
            if !line.is_empty() {
                let baseline = self.y + line_height * 0.78;
                let span = StyledSpan {
                    text: line.clone(),
                    face,
                    size,
                    color: CODE_COLOR,
                    strike: false,
                    url: None,
                };
                self.emit_span_at(
                    &span,
                    MARGIN + indent + pad,
                    baseline,
                    self.y,
                    self.y + line_height,
                );
            }
            self.y += line_height;
        }
        self.y += 4.0;
        let _ = lang;
    }

    fn layout_list(
        &mut self,
        ordered: bool,
        start: Option<u64>,
        items: &[Vec<Block>],
        indent: f32,
        depth: usize,
    ) {
        let base_size = 10.5f32;
        let line_height = 15.0f32;
        let marker_face = FaceKind::Regular;
        for (index, item) in items.iter().enumerate() {
            if self.block_budget == 0 || self.page_limit_hit {
                break;
            }
            let marker = if ordered {
                format!("{}.", start.unwrap_or(1).saturating_add(index as u64))
            } else {
                "•".to_string()
            };
            let marker_width = self.fonts.text_width(marker_face, base_size, &marker);
            let content_indent =
                (indent + marker_width + 6.0).min((CONTENT_WIDTH - 60.0).max(indent + 12.0));
            let first_paragraph = item.first().and_then(|block| match block {
                Block::Paragraph(inlines) => Some(inlines),
                _ => None,
            });
            if let Some(inlines) = first_paragraph {
                let max_width = (CONTENT_WIDTH - content_indent).max(20.0);
                let mut remaining = MAX_TEXT_CHARS;
                let lines = layout_inline_lines(
                    inlines,
                    base_size,
                    false,
                    max_width,
                    TEXT_COLOR,
                    self.fonts,
                    &mut remaining,
                );
                if !lines.is_empty() {
                    for (line_index, line) in lines.iter().enumerate() {
                        if self.page_limit_hit {
                            break;
                        }
                        self.ensure_space(line_height);
                        if self.page_limit_hit {
                            break;
                        }
                        self.draw_quote_bars(self.y, line_height);
                        let baseline = self.y + line_height * 0.80;
                        if line_index == 0 {
                            let marker_span = StyledSpan {
                                text: marker.clone(),
                                face: marker_face,
                                size: base_size,
                                color: TEXT_COLOR,
                                strike: false,
                                url: None,
                            };
                            self.emit_span_at(
                                &marker_span,
                                MARGIN + indent,
                                baseline,
                                self.y,
                                self.y + line_height,
                            );
                        }
                        self.emit_spans_at(
                            line,
                            MARGIN + content_indent,
                            baseline,
                            self.y,
                            self.y + line_height,
                        );
                        self.y += line_height;
                    }
                    if item.len() > 1 {
                        self.layout_blocks(&item[1..], content_indent, depth + 1);
                    }
                } else if item.len() > 1 {
                    self.layout_blocks(&item[1..], content_indent, depth + 1);
                }
            } else {
                self.ensure_space(line_height);
                if !self.page_limit_hit {
                    self.draw_quote_bars(self.y, line_height);
                    let baseline = self.y + line_height * 0.80;
                    let marker_span = StyledSpan {
                        text: marker,
                        face: marker_face,
                        size: base_size,
                        color: TEXT_COLOR,
                        strike: false,
                        url: None,
                    };
                    self.emit_span_at(
                        &marker_span,
                        MARGIN + indent,
                        baseline,
                        self.y,
                        self.y + line_height,
                    );
                    self.y += line_height;
                }
                self.layout_blocks(item, content_indent, depth + 1);
            }
            self.y += 2.0;
        }
        self.y += 2.0;
    }

    fn table_column_widths(
        &self,
        headers: &[Vec<Inline>],
        header_spans: &[u16],
        rows: &[Vec<Vec<Inline>>],
        row_spans: &[Vec<u16>],
        columns: usize,
        available: f32,
    ) -> Vec<f32> {
        let pad = 4.0f32;
        let min_col = 32.0f32;
        let mut desired = vec![0.0f32; columns];
        let mut apply_row = |cells: &[Vec<Inline>], spans: &[u16], header: bool| {
            for (cell_index, start, span) in table_row_cells(cells.len(), spans, columns) {
                let Some(cell) = cell_index.and_then(|index| cells.get(index)) else {
                    continue;
                };
                let text = sanitize_text(&plain_text(cell), false, MAX_TEXT_CHARS);
                let face = if header {
                    FaceKind::Bold
                } else {
                    FaceKind::Regular
                };
                let width = self.fonts.text_width(face, 9.0, &text) + 2.0 * pad;
                let per_column = width / span as f32;
                for slot in &mut desired[start..start + span] {
                    *slot = slot.max(per_column);
                }
            }
        };
        if headers.iter().any(|cell| !cell.is_empty()) {
            apply_row(headers, header_spans, true);
        }
        for (row_index, row) in rows.iter().enumerate() {
            let spans = row_spans.get(row_index).map(Vec::as_slice).unwrap_or(&[]);
            apply_row(row, spans, false);
        }
        for width in &mut desired {
            *width = width.clamp(min_col, available.max(min_col));
        }
        let total: f32 = desired.iter().sum();
        if total <= available {
            let extra = available - total;
            let sum = desired.iter().sum::<f32>().max(1.0);
            desired
                .iter()
                .map(|width| width + extra * (*width / sum))
                .collect()
        } else {
            let base_total = min_col * columns as f32;
            let remaining = (available - base_total).max(0.0);
            let weights: Vec<f32> = desired
                .iter()
                .map(|width| (width - min_col).max(0.0))
                .collect();
            let weight_sum: f32 = weights.iter().sum();
            if weight_sum <= 0.0 {
                vec![available / columns as f32; columns]
            } else {
                weights
                    .iter()
                    .map(|weight| min_col + remaining * (*weight / weight_sum))
                    .collect()
            }
        }
    }

    fn table_row_lines(
        &self,
        cells: &[Vec<Inline>],
        spans: &[u16],
        widths: &[f32],
        columns: usize,
        header: bool,
    ) -> Vec<PdfTableRowCell> {
        let pad_h = 4.0f32;
        table_row_cells(cells.len(), spans, columns)
            .into_iter()
            .map(|(cell_index, start, span)| {
                let width: f32 = widths
                    .get(start..start + span)
                    .map(|slice| slice.iter().sum())
                    .unwrap_or(32.0);
                let max_width = (width - 2.0 * pad_h).max(10.0);
                let lines = match cell_index.and_then(|index| cells.get(index)) {
                    Some(inlines) => {
                        let mut remaining = MAX_TEXT_CHARS;
                        layout_inline_lines(
                            inlines,
                            9.0,
                            header,
                            max_width,
                            TEXT_COLOR,
                            self.fonts,
                            &mut remaining,
                        )
                    }
                    None => Vec::new(),
                };
                PdfTableRowCell { start, span, lines }
            })
            .collect()
    }

    fn emit_table_row(
        &mut self,
        cells: &[PdfTableRowCell],
        widths: &[f32],
        header: bool,
        indent: f32,
    ) {
        let total_lines = cells
            .iter()
            .map(|cell| cell.lines.len())
            .max()
            .unwrap_or(0)
            .max(1);
        let line_height = 12.0f32;
        let pad_v = 4.0f32;
        let pad_h = 4.0f32;
        let mut start = 0usize;
        while start < total_lines {
            if self.page_limit_hit {
                return;
            }
            let available = (CONTENT_BOTTOM - self.y).max(0.0);
            let fit_lines = ((available - 2.0 * pad_v) / line_height).floor() as usize;
            if fit_lines == 0 {
                if self.y > MARGIN + 0.01 {
                    self.new_page();
                    continue;
                } else {
                    // Page too short for even one line; draw one anyway.
                }
            }
            let segment_lines = if fit_lines == 0 {
                1
            } else {
                (total_lines - start).min(fit_lines)
            };
            let end = start + segment_lines;
            let height = segment_lines as f32 * line_height + 2.0 * pad_v;
            let row_x = MARGIN + indent;
            let total_width: f32 = widths.iter().sum();
            let row_y = self.y;
            self.draw_quote_bars(row_y, height);
            if let Some(page) = self.pages.last_mut() {
                if header {
                    page.push(Op::Rect {
                        x: row_x,
                        y: row_y,
                        w: total_width,
                        h: height,
                        fill: Some(TABLE_HEADER_BG),
                        stroke: None,
                    });
                }
                page.push(Op::Line {
                    x1: row_x,
                    y1: row_y,
                    x2: row_x + total_width,
                    y2: row_y,
                    color: TABLE_BORDER,
                    width: 0.5,
                });
                page.push(Op::Line {
                    x1: row_x,
                    y1: row_y + height,
                    x2: row_x + total_width,
                    y2: row_y + height,
                    color: TABLE_BORDER,
                    width: 0.5,
                });
            }
            let mut x_cursor = row_x;
            for cell in cells {
                let width: f32 = widths
                    .get(cell.start..cell.start + cell.span)
                    .map(|slice| slice.iter().sum())
                    .unwrap_or(0.0);
                if let Some(page) = self.pages.last_mut() {
                    page.push(Op::Line {
                        x1: x_cursor,
                        y1: row_y,
                        x2: x_cursor,
                        y2: row_y + height,
                        color: TABLE_BORDER,
                        width: 0.5,
                    });
                }
                if cell.span > 0 {
                    for line_offset in 0..segment_lines {
                        if let Some(spans) = cell.lines.get(start + line_offset) {
                            let line_top = row_y + pad_v + line_offset as f32 * line_height;
                            let line_bottom = line_top + line_height;
                            let baseline = line_bottom - line_height * 0.20;
                            self.emit_spans_at(
                                spans,
                                x_cursor + pad_h,
                                baseline,
                                line_top,
                                line_bottom,
                            );
                        }
                    }
                }
                x_cursor += width;
            }
            if let Some(page) = self.pages.last_mut() {
                page.push(Op::Line {
                    x1: x_cursor,
                    y1: row_y,
                    x2: x_cursor,
                    y2: row_y + height,
                    color: TABLE_BORDER,
                    width: 0.5,
                });
            }
            self.y = row_y + height;
            start = end;
            if start < total_lines {
                self.new_page();
            }
        }
    }

    fn layout_table(
        &mut self,
        headers: &[Vec<Inline>],
        header_spans: &[u16],
        rows: &[Vec<Vec<Inline>>],
        row_spans: &[Vec<u16>],
        indent: f32,
    ) {
        let available = (CONTENT_WIDTH - indent).max(40.0);
        let raw_columns = table_columns(headers, header_spans, rows, row_spans);
        let width_cap = ((available / 32.0).floor() as usize).max(1);
        let columns = raw_columns.min(MAX_TABLE_COLUMNS).min(width_cap);
        if columns == 0 {
            return;
        }
        let has_header = headers.iter().any(|cell| !cell.is_empty());
        let widths =
            self.table_column_widths(headers, header_spans, rows, row_spans, columns, available);
        let header_cells =
            has_header.then(|| self.table_row_lines(headers, header_spans, &widths, columns, true));
        if self.y > MARGIN + 0.01 {
            self.y += 4.0;
        }
        if let Some(header_cells) = &header_cells {
            let header_lines = header_cells
                .iter()
                .map(|cell| cell.lines.len())
                .max()
                .unwrap_or(0)
                .max(1);
            let header_height = header_lines as f32 * 12.0 + 8.0;
            self.ensure_space(header_height.min(120.0));
            if self.page_limit_hit {
                return;
            }
            self.emit_table_row(header_cells, &widths, true, indent);
        }
        for (row_index, row) in rows.iter().enumerate() {
            if self.page_limit_hit {
                break;
            }
            let spans = row_spans.get(row_index).map(Vec::as_slice).unwrap_or(&[]);
            let row_cells = self.table_row_lines(row, spans, &widths, columns, false);
            let row_lines = row_cells
                .iter()
                .map(|cell| cell.lines.len())
                .max()
                .unwrap_or(0)
                .max(1);
            let row_height = row_lines as f32 * 12.0 + 8.0;
            if self.y + row_height > CONTENT_BOTTOM && self.y > MARGIN + 0.01 {
                self.new_page();
                if self.page_limit_hit {
                    break;
                }
                if let Some(header_cells) = &header_cells {
                    self.emit_table_row(header_cells, &widths, true, indent);
                }
            }
            self.emit_table_row(&row_cells, &widths, false, indent);
        }
        self.y += 6.0;
    }

    fn layout_block_image(&mut self, src: &str, indent: f32) -> bool {
        if self.page_limit_hit {
            return true;
        }
        let Some(image_id) = self.images.resolve(src) else {
            return false;
        };
        let Some((pixel_width, pixel_height)) = self.images.dimensions(image_id) else {
            return false;
        };
        if pixel_width == 0 || pixel_height == 0 {
            return false;
        }
        let available_width = (CONTENT_WIDTH - indent).max(20.0);
        let max_height = (CONTENT_BOTTOM - MARGIN).max(20.0);
        let mut width = available_width;
        let mut height = width * (pixel_height as f32 / pixel_width as f32);
        if height > max_height {
            height = max_height;
            width = height * (pixel_width as f32 / pixel_height as f32);
        }
        if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
            return false;
        }
        if self.y + height > CONTENT_BOTTOM && self.y > MARGIN + 0.01 {
            self.new_page();
            if self.page_limit_hit {
                return true;
            }
        }
        let x = MARGIN + indent + (available_width - width).max(0.0) / 2.0;
        let y = self.y;
        self.draw_quote_bars(y, height);
        if let Some(page) = self.pages.last_mut() {
            page.push(Op::Image {
                x,
                y,
                w: width,
                h: height,
                image: image_id,
            });
        }
        self.y += height;
        true
    }

    fn layout_image(&mut self, src: &str, alt: &str, indent: f32) {
        if !self.layout_block_image(src, indent) {
            let label = image_placeholder(alt);
            let inlines = [Inline::Text(label)];
            self.layout_paragraph_run(&inlines, indent, 10.0, 14.0, MUTED_COLOR, false);
        }
    }

    fn layout_thematic_break(&mut self, indent: f32) {
        self.ensure_space(17.0);
        if self.page_limit_hit {
            return;
        }
        self.y += 8.0;
        if let Some(page) = self.pages.last_mut() {
            page.push(Op::Line {
                x1: MARGIN + indent,
                y1: self.y,
                x2: PAGE_WIDTH - MARGIN,
                y2: self.y,
                color: RULE_COLOR,
                width: 0.8,
            });
        }
        self.y += 9.0;
    }

    fn layout_blocks(&mut self, blocks: &[Block], indent: f32, depth: usize) {
        if depth > MAX_NESTING_DEPTH {
            return;
        }
        let indent = indent.clamp(0.0, (CONTENT_WIDTH - 80.0).max(0.0));
        for block in blocks {
            if self.block_budget == 0 || self.page_limit_hit {
                break;
            }
            self.block_budget -= 1;
            match block {
                Block::Heading { level, inlines } => {
                    self.layout_heading(*level, inlines, indent);
                    self.y += 2.0;
                }
                Block::Paragraph(inlines) => {
                    self.layout_paragraph(inlines, indent, 10.5, 15.0, TEXT_COLOR, false);
                    self.y += 6.0;
                }
                Block::CodeBlock { lang, code } => {
                    self.layout_code_block(lang.as_deref(), code, indent);
                }
                Block::List {
                    ordered,
                    start,
                    items,
                } => {
                    self.layout_list(*ordered, *start, items, indent, depth + 1);
                }
                Block::BlockQuote(blocks) => {
                    if self.y > MARGIN + 0.01 {
                        self.y += 4.0;
                    }
                    let bar_x = MARGIN + indent + 2.0;
                    self.quote_bars.push(bar_x);
                    self.layout_blocks(blocks, indent + 14.0, depth + 1);
                    self.quote_bars.pop();
                    self.y += 4.0;
                }
                Block::Table {
                    headers,
                    rows,
                    header_spans,
                    row_spans,
                } => {
                    self.layout_table(headers, header_spans, rows, row_spans, indent);
                }
                Block::Image { alt, src } => {
                    self.layout_image(src, alt, indent);
                    self.y += 4.0;
                }
                Block::ThematicBreak => {
                    self.layout_thematic_break(indent);
                }
            }
        }
    }
}

struct EmbeddedFaceInfo {
    resource_name: String,
    remapped: bool,
    remapper: GlyphRemapper,
}

struct PdfFonts {
    infos: BTreeMap<FaceKind, EmbeddedFaceInfo>,
    font_dict: Dictionary,
}

fn collect_used_glyphs(
    pages: &[Vec<Op>],
    fonts: &ExportFonts,
) -> BTreeMap<FaceKind, BTreeMap<u16, char>> {
    let mut used: BTreeMap<FaceKind, BTreeMap<u16, char>> = BTreeMap::new();
    for page in pages {
        for op in page {
            if let Op::Text { text, face, .. } = op {
                let map = used.entry(*face).or_default();
                let font = fonts.face(*face);
                for ch in text.chars() {
                    let glyph = fonts.glyph_id(*face, ch);
                    let mapped = if font.glyph_index(ch).is_some() {
                        ch
                    } else {
                        '?'
                    };
                    map.entry(glyph).or_insert(mapped);
                }
            }
        }
    }
    used
}

fn build_pdf_fonts(
    doc: &mut LopdfDocument,
    fonts: &ExportFonts,
    used: &BTreeMap<FaceKind, BTreeMap<u16, char>>,
) -> Result<PdfFonts> {
    let mut font_dict = Dictionary::new();
    let mut infos = BTreeMap::new();
    for (index, (kind, used_glyphs)) in used.iter().enumerate() {
        let face_bytes = kind.bytes();
        let original = fonts.face(*kind);
        let fallback_glyph = original.glyph_index('?').map(|glyph| glyph.0);
        let mut remapper = GlyphRemapper::new();
        remapper.remap(0);
        if let Some(fallback) = fallback_glyph {
            remapper.remap(fallback);
        }
        for old_gid in used_glyphs.keys() {
            remapper.remap(*old_gid);
        }
        let (font_data, remapped) = match subsetter::subset(face_bytes, 0, &remapper) {
            Ok(bytes) if Face::parse(&bytes, 0).is_ok() => (bytes, true),
            _ => (face_bytes.to_vec(), false),
        };
        let used_new_glyphs: BTreeMap<u16, char> = used_glyphs
            .iter()
            .map(|(old_gid, ch)| (map_glyph(remapped, &remapper, *old_gid), *ch))
            .collect();
        let preferred_face = Face::parse(&font_data, 0).ok();
        let metrics = match preferred_face.as_ref() {
            Some(preferred) => font_descriptor_metrics(preferred, original),
            None => font_descriptor_metrics(original, original),
        };
        let post_script_name = metrics.post_script_name.clone();
        let descriptor_id = build_descriptor(doc, &metrics, &font_data)?;
        let cid_id = build_cid_font(
            doc,
            original,
            used_glyphs,
            remapped,
            &remapper,
            descriptor_id,
            &post_script_name,
        )?;
        let cmap_entries: Vec<(u16, char)> = used_new_glyphs
            .iter()
            .map(|(glyph, ch)| (*glyph, *ch))
            .collect();
        let cmap = build_to_unicode_cmap(&cmap_entries);
        let cmap_id = doc
            .try_add_object(Object::Stream(Stream::new(
                Dictionary::new(),
                cmap.into_bytes(),
            )))
            .map_err(lopdf_error)?;
        let mut type0 = Dictionary::new();
        type0.set("Type", Object::Name(b"Font".to_vec()));
        type0.set("Subtype", Object::Name(b"Type0".to_vec()));
        type0.set("BaseFont", Object::Name(post_script_name.into_bytes()));
        type0.set("Encoding", Object::Name(b"Identity-H".to_vec()));
        type0.set(
            "DescendantFonts",
            Object::Array(vec![Object::Reference(cid_id)]),
        );
        type0.set("ToUnicode", Object::Reference(cmap_id));
        let type0_id = doc
            .try_add_object(Object::Dictionary(type0))
            .map_err(lopdf_error)?;
        let resource_name = format!("F{index}");
        font_dict.set(resource_name.as_str(), Object::Reference(type0_id));
        infos.insert(
            *kind,
            EmbeddedFaceInfo {
                resource_name,
                remapped,
                remapper,
            },
        );
    }
    Ok(PdfFonts { infos, font_dict })
}

struct EmbeddedImage {
    resource_name: String,
    object_id: ObjectId,
}

fn build_pdf_images(doc: &mut LopdfDocument, images: &[ExportImage]) -> Result<Vec<EmbeddedImage>> {
    let mut embedded = Vec::with_capacity(images.len());
    for (index, image) in images.iter().enumerate() {
        let mut dict = Dictionary::new();
        dict.set("Type", Object::Name(b"XObject".to_vec()));
        dict.set("Subtype", Object::Name(b"Image".to_vec()));
        dict.set("Width", Object::Integer(i64::from(image.width)));
        dict.set("Height", Object::Integer(i64::from(image.height)));
        dict.set(
            "ColorSpace",
            Object::Name(image.color_space.name().to_vec()),
        );
        dict.set("BitsPerComponent", Object::Integer(8));
        dict.set("Filter", Object::Name(image.filter.name().to_vec()));
        if image.invert_cmyk {
            dict.set(
                "Decode",
                Object::Array(vec![
                    Object::Integer(1),
                    Object::Integer(0),
                    Object::Integer(1),
                    Object::Integer(0),
                    Object::Integer(1),
                    Object::Integer(0),
                    Object::Integer(1),
                    Object::Integer(0),
                ]),
            );
        }
        let stream = Stream::new(dict, image.data.clone()).with_compression(false);
        let object_id = doc
            .try_add_object(Object::Stream(stream))
            .map_err(lopdf_error)?;
        embedded.push(EmbeddedImage {
            resource_name: format!("Im{}", index + 1),
            object_id,
        });
    }
    Ok(embedded)
}

fn build_link_annotations(
    pdf: &mut LopdfDocument,
    links: &[LinkAnnotation],
) -> Result<Vec<ObjectId>> {
    let mut ids = Vec::new();
    for link in links {
        if !is_allowed_link(&link.url) {
            continue;
        }
        let x1 = link.x1.min(link.x2).clamp(0.0, PAGE_WIDTH);
        let x2 = link.x1.max(link.x2).clamp(0.0, PAGE_WIDTH);
        let y_top = link.y1.min(link.y2).clamp(0.0, PAGE_HEIGHT);
        let y_bottom = link.y1.max(link.y2).clamp(0.0, PAGE_HEIGHT);
        if x2 <= x1 || y_bottom <= y_top {
            continue;
        }
        let pdf_y1 = PAGE_HEIGHT - y_bottom;
        let pdf_y2 = PAGE_HEIGHT - y_top;
        let mut action = Dictionary::new();
        action.set("Type", Object::Name(b"Action".to_vec()));
        action.set("S", Object::Name(b"URI".to_vec()));
        action.set("URI", Object::string_literal(link.url.as_bytes().to_vec()));
        let mut annot = Dictionary::new();
        annot.set("Type", Object::Name(b"Annot".to_vec()));
        annot.set("Subtype", Object::Name(b"Link".to_vec()));
        annot.set(
            "Rect",
            Object::Array(vec![
                Object::Real(f64::from(x1)),
                Object::Real(f64::from(pdf_y1)),
                Object::Real(f64::from(x2)),
                Object::Real(f64::from(pdf_y2)),
            ]),
        );
        annot.set(
            "Border",
            Object::Array(vec![
                Object::Integer(0),
                Object::Integer(0),
                Object::Integer(0),
            ]),
        );
        annot.set("A", Object::Dictionary(action));
        let id = pdf
            .try_add_object(Object::Dictionary(annot))
            .map_err(lopdf_error)?;
        ids.push(id);
    }
    Ok(ids)
}

fn build_descriptor(
    doc: &mut LopdfDocument,
    metrics: &FontDescriptorMetrics,
    font_data: &[u8],
) -> Result<ObjectId> {
    let mut stream_dict = Dictionary::new();
    stream_dict.set("Length1", Object::Integer(font_data.len() as i64));
    let stream = Stream::new(stream_dict, font_data.to_vec()).with_compression(false);
    let font_file_id = doc
        .try_add_object(Object::Stream(stream))
        .map_err(lopdf_error)?;
    let mut descriptor = Dictionary::new();
    descriptor.set("Type", Object::Name(b"FontDescriptor".to_vec()));
    descriptor.set(
        "FontName",
        Object::Name(metrics.post_script_name.as_bytes().to_vec()),
    );
    descriptor.set("Flags", Object::Integer(32));
    descriptor.set(
        "FontBBox",
        Object::Array(
            metrics
                .bbox
                .iter()
                .map(|value| Object::Integer(*value))
                .collect(),
        ),
    );
    descriptor.set("ItalicAngle", Object::Integer(0));
    descriptor.set("Ascent", Object::Integer(metrics.ascent));
    descriptor.set("Descent", Object::Integer(metrics.descent));
    descriptor.set("CapHeight", Object::Integer(metrics.cap_height));
    descriptor.set("StemV", Object::Integer(80));
    descriptor.set("FontFile2", Object::Reference(font_file_id));
    doc.try_add_object(Object::Dictionary(descriptor))
        .map_err(lopdf_error)
}

fn build_cid_font(
    doc: &mut LopdfDocument,
    face: &Face<'_>,
    used_old_glyphs: &BTreeMap<u16, char>,
    remapped: bool,
    remapper: &GlyphRemapper,
    descriptor_id: ObjectId,
    post_script_name: &str,
) -> Result<ObjectId> {
    let units_per_em = face.units_per_em();
    if units_per_em == 0 {
        return Err(parse_error("embedded font has zero units per em"));
    }
    let scale = 1000.0 / f64::from(units_per_em);
    let mut widths: Vec<(u16, i64)> = used_old_glyphs
        .keys()
        .map(|old_gid| {
            let advance = face
                .glyph_hor_advance(GlyphId(*old_gid))
                .map(f64::from)
                .unwrap_or(f64::from(units_per_em));
            (
                map_glyph(remapped, remapper, *old_gid),
                (advance * scale).round() as i64,
            )
        })
        .collect();
    widths.sort_by_key(|(glyph, _)| *glyph);
    widths.dedup_by_key(|(glyph, _)| *glyph);
    let mut cid_system = Dictionary::new();
    cid_system.set("Registry", Object::string_literal("Adobe"));
    cid_system.set("Ordering", Object::string_literal("Identity"));
    cid_system.set("Supplement", Object::Integer(0));
    let mut cid = Dictionary::new();
    cid.set("Type", Object::Name(b"Font".to_vec()));
    cid.set("Subtype", Object::Name(b"CIDFontType2".to_vec()));
    cid.set(
        "BaseFont",
        Object::Name(post_script_name.as_bytes().to_vec()),
    );
    cid.set("CIDSystemInfo", Object::Dictionary(cid_system));
    cid.set("FontDescriptor", Object::Reference(descriptor_id));
    cid.set("DW", Object::Integer(1000));
    cid.set("W", build_width_array(&widths));
    cid.set("CIDToGIDMap", Object::Name(b"Identity".to_vec()));
    doc.try_add_object(Object::Dictionary(cid))
        .map_err(lopdf_error)
}

fn write_color(out: &mut String, color: (f32, f32, f32)) {
    let _ = write!(
        out,
        "{} {} {}",
        format_pdf_number(color.0),
        format_pdf_number(color.1),
        format_pdf_number(color.2)
    );
}

fn build_page_content(
    ops: &[Op],
    pdf_fonts: &PdfFonts,
    pdf_images: &[EmbeddedImage],
    fonts: &ExportFonts,
) -> Result<Vec<u8>> {
    let mut out = String::new();
    for op in ops {
        match op {
            Op::Text {
                x,
                baseline,
                text,
                face,
                size,
                color,
                strike,
            } => {
                let Some(info) = pdf_fonts.infos.get(face) else {
                    continue;
                };
                let mut glyphs = Vec::with_capacity(text.chars().count());
                for ch in text.chars() {
                    let old = fonts.glyph_id(*face, ch);
                    glyphs.push(map_glyph(info.remapped, &info.remapper, old));
                }
                if glyphs.is_empty() {
                    continue;
                }
                let hex = build_glyph_hex(&glyphs);
                let y = PAGE_HEIGHT - *baseline;
                out.push_str("q ");
                write_color(&mut out, *color);
                let _ = writeln!(
                    out,
                    " rg BT /{} {} Tf 1 0 0 1 {} {} Tm <{}> Tj ET Q",
                    info.resource_name,
                    format_pdf_number(*size),
                    format_pdf_number(*x),
                    format_pdf_number(y),
                    hex
                );
                if *strike {
                    let line_y = PAGE_HEIGHT - (*baseline - *size * 0.30);
                    out.push_str("q ");
                    write_color(
                        &mut out,
                        (
                            color.0 * 0.8 + 0.1,
                            color.1 * 0.8 + 0.1,
                            color.2 * 0.8 + 0.1,
                        ),
                    );
                    let _ = writeln!(
                        out,
                        " RG {} w {} {} m {} {} l S Q",
                        format_pdf_number((size * 0.06).max(0.5)),
                        format_pdf_number(*x),
                        format_pdf_number(line_y),
                        format_pdf_number(*x + fonts.text_width(*face, *size, text)),
                        format_pdf_number(line_y)
                    );
                }
            }
            Op::Rect {
                x,
                y,
                w,
                h,
                fill,
                stroke,
            } => {
                let pdf_y = PAGE_HEIGHT - (*y + *h);
                if let Some(color) = fill {
                    out.push_str("q ");
                    write_color(&mut out, *color);
                    let _ = writeln!(
                        out,
                        " rg {} {} {} {} re f Q",
                        format_pdf_number(*x),
                        format_pdf_number(pdf_y),
                        format_pdf_number(*w),
                        format_pdf_number(*h)
                    );
                }
                if let Some((color, width)) = stroke {
                    out.push_str("q ");
                    write_color(&mut out, *color);
                    let _ = writeln!(
                        out,
                        " RG {} w {} {} {} {} re S Q",
                        format_pdf_number(*width),
                        format_pdf_number(*x),
                        format_pdf_number(pdf_y),
                        format_pdf_number(*w),
                        format_pdf_number(*h)
                    );
                }
            }
            Op::Line {
                x1,
                y1,
                x2,
                y2,
                color,
                width,
            } => {
                out.push_str("q ");
                write_color(&mut out, *color);
                let _ = writeln!(
                    out,
                    " RG {} w {} {} m {} {} l S Q",
                    format_pdf_number(*width),
                    format_pdf_number(*x1),
                    format_pdf_number(PAGE_HEIGHT - *y1),
                    format_pdf_number(*x2),
                    format_pdf_number(PAGE_HEIGHT - *y2)
                );
            }
            Op::Image { x, y, w, h, image } => {
                if let Some(embedded) = pdf_images.get(*image) {
                    let pdf_y = PAGE_HEIGHT - (*y + *h);
                    let _ = writeln!(
                        out,
                        "q {} 0 0 {} {} {} cm /{} Do Q",
                        format_pdf_number(*w),
                        format_pdf_number(*h),
                        format_pdf_number(*x),
                        format_pdf_number(pdf_y),
                        embedded.resource_name
                    );
                }
            }
        }
    }
    Ok(out.into_bytes())
}

/// Exports a shared-IR document to a multi-page A4 PDF with embedded,
/// subsetted Noto Sans fonts. `title`, when present, is written to the PDF
/// Info dictionary. Uses default [`ExportOptions`] (no image base directory,
/// page numbers enabled).
pub fn document_to_pdf(doc: &Document, title: Option<&str>) -> Result<Vec<u8>> {
    document_to_pdf_with_options(doc, title, &ExportOptions::default())
}

/// Exports a shared-IR document to a multi-page A4 PDF with embedded,
/// subsetted Noto Sans fonts, optional local images, clickable link
/// annotations, and page numbers.
pub fn document_to_pdf_with_options(
    doc: &Document,
    title: Option<&str>,
    options: &ExportOptions,
) -> Result<Vec<u8>> {
    let fonts = ExportFonts::new()?;
    let mut builder = LayoutBuilder::new(&fonts, options.base_dir.clone());
    builder.layout_blocks(&doc.blocks, 0.0, 0);
    let LayoutBuilder {
        mut pages,
        links,
        images,
        ..
    } = builder;
    let images = images.images;
    if options.page_numbers && !pages.is_empty() {
        let total = pages.len();
        let baseline = PAGE_HEIGHT - PAGE_NUMBER_BASELINE_FROM_BOTTOM;
        for (index, page) in pages.iter_mut().enumerate() {
            let label = format!("{}  /  {}", index + 1, total);
            let width = fonts.text_width(FaceKind::Regular, PAGE_NUMBER_SIZE, &label);
            let x = PAGE_WIDTH - MARGIN - width;
            page.push(Op::Text {
                x,
                baseline,
                text: label,
                face: FaceKind::Regular,
                size: PAGE_NUMBER_SIZE,
                color: MUTED_COLOR,
                strike: false,
            });
        }
    }
    let used = collect_used_glyphs(&pages, &fonts);

    let mut pdf = LopdfDocument::with_version("1.4");
    let pdf_fonts = build_pdf_fonts(&mut pdf, &fonts, &used)?;
    let pdf_images = build_pdf_images(&mut pdf, &images)?;
    let pages_id = pdf.new_object_id();
    let mut page_ids = Vec::with_capacity(pages.len());
    for (page_index, ops) in pages.iter().enumerate() {
        let content = build_page_content(ops, &pdf_fonts, &pdf_images, &fonts)?;
        let content_id = pdf
            .try_add_object(Object::Stream(Stream::new(Dictionary::new(), content)))
            .map_err(lopdf_error)?;
        let mut resources = Dictionary::new();
        resources.set("Font", Object::Dictionary(pdf_fonts.font_dict.clone()));
        resources.set(
            "ProcSet",
            Object::Array(vec![
                Object::Name(b"PDF".to_vec()),
                Object::Name(b"Text".to_vec()),
                Object::Name(b"ImageB".to_vec()),
                Object::Name(b"ImageC".to_vec()),
                Object::Name(b"ImageI".to_vec()),
            ]),
        );
        let mut used_images = std::collections::BTreeSet::new();
        for op in ops {
            if let Op::Image { image, .. } = op {
                used_images.insert(*image);
            }
        }
        if !used_images.is_empty() {
            let mut xobjects = Dictionary::new();
            for image in used_images {
                if let Some(embedded) = pdf_images.get(image) {
                    xobjects.set(
                        embedded.resource_name.as_str(),
                        Object::Reference(embedded.object_id),
                    );
                }
            }
            resources.set("XObject", Object::Dictionary(xobjects));
        }
        let resources_id = pdf
            .try_add_object(Object::Dictionary(resources))
            .map_err(lopdf_error)?;
        let mut page = Dictionary::new();
        page.set("Type", Object::Name(b"Page".to_vec()));
        page.set("Parent", Object::Reference(pages_id));
        page.set(
            "MediaBox",
            Object::Array(vec![
                Object::Real(0.0),
                Object::Real(0.0),
                Object::Real(f64::from(PAGE_WIDTH)),
                Object::Real(f64::from(PAGE_HEIGHT)),
            ]),
        );
        page.set("Resources", Object::Reference(resources_id));
        page.set("Contents", Object::Reference(content_id));
        if let Some(page_links) = links.get(page_index) {
            let annot_ids = build_link_annotations(&mut pdf, page_links)?;
            if !annot_ids.is_empty() {
                page.set(
                    "Annots",
                    Object::Array(annot_ids.iter().map(|id| Object::Reference(*id)).collect()),
                );
            }
        }
        let page_id = pdf
            .try_add_object(Object::Dictionary(page))
            .map_err(lopdf_error)?;
        page_ids.push(page_id);
    }
    let mut pages_dict = Dictionary::new();
    pages_dict.set("Type", Object::Name(b"Pages".to_vec()));
    pages_dict.set(
        "Kids",
        Object::Array(page_ids.iter().map(|id| Object::Reference(*id)).collect()),
    );
    pages_dict.set("Count", Object::Integer(page_ids.len() as i64));
    pdf.objects.insert(pages_id, Object::Dictionary(pages_dict));
    let catalog_id = pdf
        .try_add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        })
        .map_err(lopdf_error)?;
    pdf.trailer.set("Root", Object::Reference(catalog_id));
    let mut info = Dictionary::new();
    info.set("Producer", Object::string_literal("Notes"));
    info.set("Creator", Object::string_literal("Notes"));
    if let Some(title) = title {
        let clean: String = title
            .chars()
            .filter(|ch| !ch.is_control())
            .take(500)
            .collect();
        let clean = clean.trim();
        if !clean.is_empty() {
            info.set("Title", pdf_utf16_string(clean));
        }
    }
    let info_id = pdf
        .try_add_object(Object::Dictionary(info))
        .map_err(lopdf_error)?;
    pdf.trailer.set("Info", Object::Reference(info_id));

    let mut bytes = Vec::new();
    pdf.save_to(&mut bytes).map_err(CoreError::Io)?;
    Ok(bytes)
}

// ---------------------------------------------------------------------------
// DOCX export
// ---------------------------------------------------------------------------

const DOCX_CODE_FONT: &str = "Consolas";
const DOCX_MAX_TABLE_ROWS: usize = 2_000;
const DOCX_MAX_PARAGRAPHS: usize = MAX_BLOCKS;
const DOCX_IMAGE_MAX_WIDTH: f32 = 468.0;
const DOCX_IMAGE_MAX_HEIGHT: f32 = 648.0;
const DOCX_IMAGE_DPI_SCALE: f32 = 0.75;
const DOCX_LINK_COLOR: Rgb = Rgb(0x05, 0x40, 0xA6);
const DOCX_MUTED_COLOR: Rgb = Rgb(0x6B, 0x70, 0x78);
const DOCX_QUOTE_COLOR: Rgb = Rgb(0x50, 0x52, 0x58);
const DOCX_CODE_COLOR: Rgb = Rgb(0x1E, 0x1E, 0x24);
const DOCX_CODE_BG: Rgb = Rgb(0xF5, 0xF5, 0xF7);
const DOCX_INLINE_CODE_BG: Rgb = Rgb(0xF0, 0xF0, 0xF2);
const DOCX_RULE_COLOR: Rgb = Rgb(0xB0, 0xB4, 0xBC);
const DOCX_MAX_LINK_BYTES: usize = 2048;

#[derive(Clone, Debug)]
struct DocxImage {
    media: String,
    width: u32,
    height: u32,
}

fn docx_heading_style(level: u8) -> String {
    format!("Heading{}", level.clamp(1, 6))
}

fn docx_heading_size(level: u8) -> f32 {
    match level.clamp(1, 6) {
        1 => 22.0,
        2 => 18.0,
        3 => 15.0,
        4 => 13.0,
        5 => 12.0,
        _ => 11.0,
    }
}

fn clean_title(title: &str) -> Option<String> {
    let clean: String = title
        .chars()
        .filter(|ch| !ch.is_control())
        .take(500)
        .collect();
    let clean = clean.trim();
    (!clean.is_empty()).then(|| clean.to_string())
}

fn clean_link(url: &str) -> Option<String> {
    let clean: String = url
        .trim()
        .chars()
        .filter(|ch| !ch.is_control())
        .take(DOCX_MAX_LINK_BYTES)
        .collect();
    (!clean.is_empty()).then_some(clean)
}

fn docx_image_size(width: u32, height: u32) -> (f32, f32) {
    let mut w = width as f32 * DOCX_IMAGE_DPI_SCALE;
    let mut h = height as f32 * DOCX_IMAGE_DPI_SCALE;
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 {
        return (1.0, 1.0);
    }
    let scale = (DOCX_IMAGE_MAX_WIDTH / w)
        .min(DOCX_IMAGE_MAX_HEIGHT / h)
        .min(1.0);
    w = (w * scale).max(1.0);
    h = (h * scale).max(1.0);
    (w, h)
}

fn load_docx_image(
    base_canonical: &Path,
    relative: &Path,
    canonical: &Path,
) -> Option<(Vec<u8>, u32, u32, &'static str)> {
    if !canonical.starts_with(base_canonical) {
        return None;
    }
    let metadata = fs::metadata(canonical).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_IMAGE_BYTES {
        return None;
    }
    let bytes = fs::read(canonical).ok()?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_IMAGE_BYTES {
        return None;
    }
    let extension = relative
        .extension()
        .and_then(|extension| extension.to_str())?
        .to_ascii_lowercase();
    match extension.as_str() {
        "png" => {
            let image = decode_png(&bytes)?;
            Some((bytes, image.width, image.height, "png"))
        }
        "jpg" | "jpeg" => {
            let info = parse_jpeg_info(&bytes)?;
            Some((bytes, info.width, info.height, "jpeg"))
        }
        _ => None,
    }
}

fn docx_indent_props(indent: f32) -> ParaProps {
    if indent > 0.0 {
        ParaProps {
            indent_left: Some(indent),
            ..Default::default()
        }
    } else {
        ParaProps::default()
    }
}

struct DocxBuilder {
    doc: WordDocument,
    base_dir: Option<PathBuf>,
    base_canonical: Option<PathBuf>,
    image_cache: BTreeMap<String, Option<DocxImage>>,
    image_count: usize,
    block_budget: usize,
    paragraph_budget: usize,
}

struct DocxList<'a> {
    ordered: bool,
    start: Option<u64>,
    items: &'a [Vec<Block>],
}

impl DocxBuilder {
    fn new(title: Option<&str>, base_dir: Option<&Path>) -> Self {
        let mut doc = WordDocument::new();
        if let Some(title) = title.and_then(clean_title) {
            doc.core.title = title;
        }
        let base_dir = base_dir.map(Path::to_path_buf);
        let base_canonical = base_dir
            .as_deref()
            .and_then(|dir| fs::canonicalize(dir).ok());
        Self {
            doc,
            base_dir,
            base_canonical,
            image_cache: BTreeMap::new(),
            image_count: 0,
            block_budget: MAX_BLOCKS,
            paragraph_budget: DOCX_MAX_PARAGRAPHS,
        }
    }

    fn fill_inlines(
        &mut self,
        paragraph: &mut Paragraph,
        inlines: &[Inline],
        props: &CharProps,
        remaining: &mut usize,
        depth: usize,
    ) {
        if depth > MAX_NESTING_DEPTH {
            return;
        }
        for inline in inlines {
            if *remaining == 0 {
                break;
            }
            match inline {
                Inline::Text(text) => {
                    let clean = sanitize_text(text, true, *remaining);
                    *remaining = remaining.saturating_sub(clean.chars().count());
                    paragraph.push_text(&clean, props);
                }
                Inline::Bold(children) => {
                    let mut nested = props.clone();
                    nested.bold = Some(true);
                    self.fill_inlines(paragraph, children, &nested, remaining, depth + 1);
                }
                Inline::Italic(children) => {
                    let mut nested = props.clone();
                    nested.italic = Some(true);
                    self.fill_inlines(paragraph, children, &nested, remaining, depth + 1);
                }
                Inline::Strikethrough(children) => {
                    let mut nested = props.clone();
                    nested.strike = Some(true);
                    self.fill_inlines(paragraph, children, &nested, remaining, depth + 1);
                }
                Inline::Code(text) => {
                    let mut nested = props.clone();
                    nested.font = Some(DOCX_CODE_FONT.to_string());
                    nested.shading = Some(DOCX_INLINE_CODE_BG);
                    let clean = sanitize_text(text, false, *remaining);
                    *remaining = remaining.saturating_sub(clean.chars().count());
                    paragraph.push_text(&clean, &nested);
                }
                Inline::Link { text, url } => {
                    let mut nested = props.clone();
                    if let Some(link) = clean_link(url) {
                        nested.link = Some(link);
                        nested.color = Some(TextColor::Rgb(DOCX_LINK_COLOR));
                        nested.underline = Some(Underline::Single);
                    }
                    self.fill_inlines(paragraph, text, &nested, remaining, depth + 1);
                }
                Inline::Image { alt, src } => {
                    if let Some(image) = self.resolve_image(src) {
                        let (w, h) = docx_image_size(image.width, image.height);
                        paragraph.push_object(
                            InlineObject::Image {
                                media: image.media,
                                w,
                                h,
                                alt: alt.clone(),
                                float: Default::default(),
                                crop: [0.0; 4],
                                fx: Default::default(),
                                ole: None,
                            },
                            props,
                        );
                    } else {
                        let placeholder =
                            sanitize_text(&image_placeholder(alt), false, (*remaining).min(512));
                        *remaining = remaining.saturating_sub(placeholder.chars().count());
                        let mut muted = props.clone();
                        if muted.color.is_none() {
                            muted.color = Some(TextColor::Rgb(DOCX_MUTED_COLOR));
                        }
                        paragraph.push_text(&placeholder, &muted);
                    }
                }
                Inline::LineBreak => {
                    if *remaining > 0 {
                        paragraph.push_text("\n", props);
                        *remaining = remaining.saturating_sub(1);
                    }
                }
            }
        }
    }

    fn inline_paragraph(
        &mut self,
        inlines: &[Inline],
        properties: ParaProps,
        base_props: &CharProps,
    ) -> Paragraph {
        let mut paragraph = Paragraph::new();
        paragraph.props = properties;
        let mut remaining = MAX_TEXT_CHARS;
        self.fill_inlines(&mut paragraph, inlines, base_props, &mut remaining, 0);
        paragraph
    }

    fn heading_paragraph(
        &mut self,
        level: u8,
        inlines: &[Inline],
        indent: f32,
        base_props: &CharProps,
    ) -> Paragraph {
        let level = level.clamp(1, 6);
        let style_id = docx_heading_style(level);
        let mut properties = docx_indent_props(indent);
        let has_style = self.doc.styles.get(&style_id).is_some();
        let mut props = base_props.clone();
        if has_style {
            properties.style = Some(style_id);
        } else {
            props.bold = Some(true);
            props.size = Some(docx_heading_size(level));
        }
        self.inline_paragraph(inlines, properties, &props)
    }

    fn push_paragraph(&mut self, out: &mut Vec<Arc<WordBlock>>, paragraph: Paragraph) -> bool {
        if self.paragraph_budget == 0 {
            return false;
        }
        self.paragraph_budget -= 1;
        out.push(para_block(paragraph));
        true
    }

    fn code_block(&mut self, code: &str, indent: f32, out: &mut Vec<Arc<WordBlock>>) {
        let sanitized = sanitize_code(code, MAX_CODE_CHARS);
        if sanitized.is_empty() {
            return;
        }
        let props = CharProps {
            font: Some(DOCX_CODE_FONT.to_string()),
            size: Some(9.0),
            color: Some(TextColor::Rgb(DOCX_CODE_COLOR)),
            ..Default::default()
        };
        for (index, line) in sanitized.split('\n').take(MAX_CODE_LINES).enumerate() {
            let mut paragraph = Paragraph::new();
            paragraph.props = ParaProps {
                indent_left: Some(indent + 6.0),
                space_before: Some(if index == 0 { 4.0 } else { 0.0 }),
                space_after: Some(0.0),
                line_spacing: Some(LineSpacing::Multiple(1.0)),
                shading: Some(DOCX_CODE_BG),
                ..Default::default()
            };
            if !line.is_empty() {
                paragraph.push_text(line, &props);
            }
            if !self.push_paragraph(out, paragraph) {
                break;
            }
        }
    }

    fn list(
        &mut self,
        list: DocxList<'_>,
        indent: f32,
        base_props: &CharProps,
        depth: usize,
        out: &mut Vec<Arc<WordBlock>>,
    ) {
        if depth > MAX_NESTING_DEPTH {
            return;
        }
        let content_indent = (indent + 20.0).min(DOCX_IMAGE_MAX_WIDTH);
        let start = list.start.unwrap_or(1);
        for (index, item) in list.items.iter().enumerate() {
            if self.block_budget == 0 || self.paragraph_budget == 0 {
                break;
            }
            let marker = if list.ordered {
                format!("{}. ", start.saturating_add(index as u64))
            } else {
                "• ".to_string()
            };
            let hanging = (content_indent - indent).max(1.0);
            let mut remaining_blocks = item.as_slice();
            if let Some(Block::Paragraph(inlines)) = remaining_blocks.first() {
                let mut paragraph = Paragraph::new();
                paragraph.props = ParaProps {
                    indent_left: Some(content_indent),
                    indent_first: Some(-hanging),
                    ..Default::default()
                };
                paragraph.push_text(marker.trim_end(), base_props);
                paragraph.push_text(" ", base_props);
                let mut remaining =
                    MAX_TEXT_CHARS.saturating_sub(marker.chars().count().saturating_add(1));
                self.fill_inlines(&mut paragraph, inlines, base_props, &mut remaining, 0);
                if !self.push_paragraph(out, paragraph) {
                    break;
                }
                remaining_blocks = &remaining_blocks[1..];
            } else {
                let mut paragraph = Paragraph::new();
                paragraph.props = ParaProps {
                    indent_left: Some(content_indent),
                    indent_first: Some(-hanging),
                    ..Default::default()
                };
                paragraph.push_text(marker.trim_end(), base_props);
                if !self.push_paragraph(out, paragraph) {
                    break;
                }
            }
            self.convert_blocks(remaining_blocks, content_indent, base_props, depth + 1, out);
        }
    }

    fn table_cell(
        &mut self,
        inlines: &[Inline],
        header: bool,
        props: &CharProps,
        width: f32,
    ) -> Cell {
        let mut cell = Cell::empty();
        cell.props.width = Some(width);
        if self.paragraph_budget == 0 {
            return cell;
        }
        self.paragraph_budget -= 1;
        let mut cell_props = props.clone();
        if header {
            cell_props.bold = Some(true);
        }
        let mut paragraph = Paragraph::new();
        let mut remaining = MAX_TEXT_CHARS;
        self.fill_inlines(&mut paragraph, inlines, &cell_props, &mut remaining, 0);
        cell.blocks = vec![para_block(paragraph)];
        cell
    }

    fn docx_table_row(
        &mut self,
        inlines: &[Vec<Inline>],
        spans: &[u16],
        columns: usize,
        column_width: f32,
        header: bool,
        props: &CharProps,
    ) -> Vec<Cell> {
        let mut cells = Vec::with_capacity(columns);
        for (cell_index, _start, span) in table_row_cells(inlines.len(), spans, columns) {
            let cell_inlines = cell_index
                .and_then(|index| inlines.get(index))
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let mut cell = self.table_cell(cell_inlines, header, props, column_width * span as f32);
            cell.props.span = span.clamp(1, 50) as u32;
            cells.push(cell);
        }
        cells
    }

    fn table(
        &mut self,
        headers: &[Vec<Inline>],
        rows: &[Vec<Vec<Inline>>],
        header_spans: &[u16],
        row_spans: &[Vec<u16>],
        indent: f32,
        props: &CharProps,
    ) -> Option<Table> {
        let raw_columns = table_columns(headers, header_spans, rows, row_spans);
        let columns = raw_columns.min(MAX_TABLE_COLUMNS);
        if columns == 0 {
            return None;
        }
        let available = (DOCX_IMAGE_MAX_WIDTH - indent).clamp(120.0, DOCX_IMAGE_MAX_WIDTH);
        let width = (available / columns as f32).max(24.0);
        let mut word_rows: Vec<Row> = Vec::new();
        let has_header = headers.iter().take(columns).any(|cell| !cell.is_empty());
        if has_header && self.paragraph_budget > 0 {
            let cells = self.docx_table_row(headers, header_spans, columns, width, true, props);
            word_rows.push(Row {
                props: RowProps {
                    header: true,
                    ..Default::default()
                },
                cells,
                ..Default::default()
            });
        }
        for (row_index, row) in rows.iter().take(DOCX_MAX_TABLE_ROWS).enumerate() {
            if self.paragraph_budget == 0 || self.block_budget == 0 {
                break;
            }
            let spans = row_spans.get(row_index).map(Vec::as_slice).unwrap_or(&[]);
            let cells = self.docx_table_row(row, spans, columns, width, false, props);
            word_rows.push(Row {
                cells,
                ..Default::default()
            });
        }
        if word_rows.is_empty() {
            return None;
        }
        let grid = vec![width; columns];
        Some(Table {
            props: TableProps {
                style: Some("TableGrid".to_string()),
                indent: (indent > 0.0).then_some(indent),
                ..Default::default()
            },
            grid,
            rows: word_rows,
            ..Default::default()
        })
    }

    fn resolve_image(&mut self, src: &str) -> Option<DocxImage> {
        let base_dir = self.base_dir.as_ref()?.clone();
        let base_canonical = self.base_canonical.as_ref()?.clone();
        let relative = validate_relative_image_path(src)?;
        let joined = base_dir.join(&relative);
        let Ok(canonical) = fs::canonicalize(&joined) else {
            return None;
        };
        let key = canonical.to_string_lossy().into_owned();
        if let Some(cached) = self.image_cache.get(&key) {
            return cached.clone();
        }
        if self.image_count >= MAX_IMAGES {
            self.image_cache.insert(key, None);
            return None;
        }
        let resolved = load_docx_image(&base_canonical, &relative, &canonical).map(
            |(bytes, width, height, ext)| {
                let media = self.doc.add_media(bytes, ext);
                self.image_count += 1;
                DocxImage {
                    media,
                    width,
                    height,
                }
            },
        );
        self.image_cache.insert(key, resolved.clone());
        resolved
    }

    fn image_paragraph(
        &mut self,
        alt: &str,
        src: &str,
        indent: f32,
        base_props: &CharProps,
    ) -> Paragraph {
        let mut paragraph = Paragraph::new();
        paragraph.props = docx_indent_props(indent);
        if let Some(image) = self.resolve_image(src) {
            let (w, h) = docx_image_size(image.width, image.height);
            paragraph.push_object(
                InlineObject::Image {
                    media: image.media,
                    w,
                    h,
                    alt: alt.to_string(),
                    float: Default::default(),
                    crop: [0.0; 4],
                    fx: Default::default(),
                    ole: None,
                },
                base_props,
            );
        } else {
            let mut props = base_props.clone();
            if props.color.is_none() {
                props.color = Some(TextColor::Rgb(DOCX_MUTED_COLOR));
            }
            let placeholder = sanitize_text(&image_placeholder(alt), false, MAX_TEXT_CHARS);
            paragraph.push_text(&placeholder, &props);
        }
        paragraph
    }

    fn thematic_break_paragraph(&self, indent: f32) -> Paragraph {
        let mut border = Border::single(0.75);
        border.color = Some(DOCX_RULE_COLOR);
        border.space = 1.0;
        let mut paragraph = Paragraph::new();
        paragraph.props = ParaProps {
            indent_left: (indent > 0.0).then_some(indent),
            space_before: Some(6.0),
            space_after: Some(6.0),
            borders: Some(Borders {
                bottom: Some(border),
                ..Default::default()
            }),
            ..Default::default()
        };
        paragraph
    }

    fn convert_blocks(
        &mut self,
        blocks: &[Block],
        indent: f32,
        base_props: &CharProps,
        depth: usize,
        out: &mut Vec<Arc<WordBlock>>,
    ) {
        if depth > MAX_NESTING_DEPTH {
            return;
        }
        let indent = indent.clamp(0.0, (DOCX_IMAGE_MAX_WIDTH - 80.0).max(0.0));
        for block in blocks {
            if self.block_budget == 0 || self.paragraph_budget == 0 {
                break;
            }
            self.block_budget -= 1;
            match block {
                Block::Heading { level, inlines } => {
                    let paragraph = self.heading_paragraph(*level, inlines, indent, base_props);
                    self.push_paragraph(out, paragraph);
                }
                Block::Paragraph(inlines) => {
                    let paragraph =
                        self.inline_paragraph(inlines, docx_indent_props(indent), base_props);
                    self.push_paragraph(out, paragraph);
                }
                Block::CodeBlock { code, .. } => {
                    self.code_block(code, indent, out);
                }
                Block::List {
                    ordered,
                    start,
                    items,
                } => {
                    self.list(
                        DocxList {
                            ordered: *ordered,
                            start: *start,
                            items,
                        },
                        indent,
                        base_props,
                        depth + 1,
                        out,
                    );
                }
                Block::BlockQuote(children) => {
                    let mut quote_props = base_props.clone();
                    quote_props.italic = Some(true);
                    if quote_props.color.is_none() {
                        quote_props.color = Some(TextColor::Rgb(DOCX_QUOTE_COLOR));
                    }
                    self.convert_blocks(children, indent + 18.0, &quote_props, depth + 1, out);
                }
                Block::Table {
                    headers,
                    rows,
                    header_spans,
                    row_spans,
                } => {
                    if let Some(table) =
                        self.table(headers, rows, header_spans, row_spans, indent, base_props)
                    {
                        out.push(Arc::new(WordBlock::Table(table)));
                    }
                }
                Block::Image { alt, src } => {
                    let paragraph = self.image_paragraph(alt, src, indent, base_props);
                    self.push_paragraph(out, paragraph);
                }
                Block::ThematicBreak => {
                    let paragraph = self.thematic_break_paragraph(indent);
                    self.push_paragraph(out, paragraph);
                }
            }
        }
    }

    fn convert_blocks_for(&mut self, doc: &Document) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        let base_props = CharProps::default();
        self.convert_blocks(&doc.blocks, 0.0, &base_props, 0, &mut out);
        self.doc.body = out;
        self.doc.ensure_nonempty();
        craft_docx::write(&self.doc).map_err(|err| parse_error(format!("DOCX write failed: {err}")))
    }
}

/// Exports a shared-IR document to a DOCX package using `craft-wordmodel` and
/// `craft-docx`.
///
/// Headings use built-in Word heading styles (`Heading1`..`Heading6`), inline
/// runs map to bold/italic/strikethrough/underline/link character properties,
/// inline code and code blocks use a monospace font with light shading, lists
/// are rendered as indented text-prefixed paragraphs (not native Word list
/// numbering), block quotes are indented italic gray paragraphs, tables use the
/// built-in `TableGrid` style with a bold header row and horizontal cell spans,
/// and thematic breaks become
/// bottom-bordered paragraphs. Local relative PNG/JPEG images under `base_dir`
/// are embedded as Word media (falling back to `[Image: alt]` placeholders when
/// absent, unsafe, remote, corrupt, or over the same size/pixel caps as PDF
/// export). When `title` is present it is stored in the document core
/// properties. No external tools are required; inputs are bounded like PDF
/// export.
pub fn document_to_docx(
    doc: &Document,
    title: Option<&str>,
    base_dir: Option<&Path>,
) -> Result<Vec<u8>> {
    DocxBuilder::new(title, base_dir).convert_blocks_for(doc)
}

// ---------------------------------------------------------------------------
// PPTX export
// ---------------------------------------------------------------------------

const PPTX_CODE_FONT: &str = "Consolas";
const PPTX_SLIDE_WIDTH: f64 = 960.0;
const PPTX_SLIDE_HEIGHT: f64 = 540.0;
const PPTX_MARGIN_X: f64 = 48.0;
const PPTX_CONTENT_WIDTH: f64 = PPTX_SLIDE_WIDTH - 2.0 * PPTX_MARGIN_X;
const PPTX_TITLE_Y: f64 = 28.0;
const PPTX_TITLE_HEIGHT: f64 = 64.0;
const PPTX_TITLE_SIZE: f64 = 30.0;
const PPTX_BODY_TOP: f64 = 108.0;
const PPTX_BODY_TOP_NO_TITLE: f64 = 48.0;
const PPTX_BODY_BOTTOM_MARGIN: f64 = 36.0;
const PPTX_BODY_HEIGHT: f64 = PPTX_SLIDE_HEIGHT - PPTX_BODY_TOP - PPTX_BODY_BOTTOM_MARGIN;
const PPTX_BODY_HEIGHT_NO_TITLE: f64 =
    PPTX_SLIDE_HEIGHT - PPTX_BODY_TOP_NO_TITLE - PPTX_BODY_BOTTOM_MARGIN;
const PPTX_BODY_FONT_SIZE: f64 = 18.0;
const PPTX_LINE_HEIGHT_SCALE: f64 = 1.25;
const PPTX_BODY_SPACE_AFTER: f64 = 4.0;
const PPTX_CODE_FONT_SIZE: f64 = 12.0;
const PPTX_TABLE_FONT_SIZE: f64 = 12.0;
const PPTX_TABLE_ROW_MIN_HEIGHT: f64 = 28.0;
const PPTX_TABLE_ROW_MAX_HEIGHT: f64 = 96.0;
const PPTX_TABLE_CHUNK_HEIGHT: f64 = 360.0;
const PPTX_ITEM_GAP: f64 = 8.0;
const PPTX_LIST_INDENT: f64 = 24.0;
const PPTX_QUOTE_INDENT: f64 = 24.0;
const PPTX_MAX_BLOCKS_PER_SLIDE: usize = 12;
const PPTX_MAX_CHARS_PER_SLIDE: usize = 1800;
const PPTX_MAX_LINES_PER_SLIDE: usize = 18;
const PPTX_MAX_SLIDES: usize = 500;
const PPTX_MAX_TABLE_ROWS: usize = 2_000;
const PPTX_MAX_TABLE_ROWS_PER_SHAPE: usize = 25;
const PPTX_MAX_TABLE_COLUMNS: usize = 12;
const PPTX_MAX_CELL_CHARS: usize = 500;
const PPTX_MAX_TITLE_CHARS: usize = 120;
const PPTX_MAX_CODE_CHARS: usize = 40_000;
const PPTX_MAX_CODE_LINES: usize = 500;
const PPTX_MAX_CODE_LINE_CHARS: usize = 96;

const PPTX_TEXT_RGB: (u8, u8, u8) = (26, 26, 31);
const PPTX_HEADING_RGB: (u8, u8, u8) = (13, 18, 28);
const PPTX_LINK_RGB: (u8, u8, u8) = (13, 64, 166);
const PPTX_MUTED_RGB: (u8, u8, u8) = (107, 112, 120);
const PPTX_QUOTE_RGB: (u8, u8, u8) = (80, 82, 88);
const PPTX_CODE_RGB: (u8, u8, u8) = (30, 30, 36);

#[derive(Clone)]
struct PptxRunStyle {
    size: Option<f64>,
    bold: Option<bool>,
    italic: Option<bool>,
    strike: bool,
    font: Option<String>,
    color: Option<(u8, u8, u8)>,
    link: Option<String>,
}

impl PptxRunStyle {
    fn new(size: f64, bold: bool, italic: bool, color: (u8, u8, u8)) -> Self {
        Self {
            size: Some(size),
            bold: bold.then_some(true),
            italic: italic.then_some(true),
            strike: false,
            font: None,
            color: Some(color),
            link: None,
        }
    }

    fn run_props(&self) -> PptxRunProps {
        let link = self
            .link
            .as_deref()
            .filter(|url| !url.is_empty())
            .map(|url| PptxHyperlink {
                action: PptxAction::Url {
                    url: url.to_string(),
                },
                tooltip: String::new(),
                highlight_click: false,
                sound: None,
                stop_sound: false,
                zoom_return: None,
            });
        PptxRunProps {
            font: self.font.clone(),
            size: self.size,
            bold: self.bold,
            italic: self.italic,
            strike: self.strike.then_some(PptxStrike::Single),
            fill: self
                .color
                .map(|(r, g, b)| PptxFill::solid(PptxColorRef::rgb(PptxRgba::rgb(r, g, b)))),
            link,
            ..Default::default()
        }
    }
}

fn pptx_paragraph_props(
    indent: f64,
    space_after: f64,
    align: Option<PptxAlign>,
    hanging: bool,
) -> PptxParaProps {
    let (margin_left, first_indent) = if hanging {
        (Some(indent + PPTX_LIST_INDENT), Some(-PPTX_LIST_INDENT))
    } else if indent > 0.0 {
        (Some(indent), None)
    } else {
        (None, None)
    };
    PptxParaProps {
        margin_left,
        indent: first_indent,
        align,
        space_after: Some(PptxSpacing::Pts(space_after.max(0.0))),
        ..Default::default()
    }
}

fn pptx_text_body(paragraphs: Vec<PptxParagraph>) -> PptxTextBody {
    PptxTextBody {
        body: PptxBodyProps {
            inset_l: Some(0.0),
            inset_t: Some(0.0),
            inset_r: Some(0.0),
            inset_b: Some(0.0),
            anchor: Some(PptxAnchor::Top),
            wrap: Some(true),
            ..Default::default()
        },
        paragraphs,
        ..Default::default()
    }
}

fn push_pptx_text(paragraph: &mut PptxParagraph, text: &str, style: &PptxRunStyle) {
    if text.is_empty() {
        return;
    }
    paragraph.runs.push(PptxRun {
        text: text.to_string(),
        props: style.run_props(),
        kind: PptxRunKind::Text,
    });
}

fn push_pptx_break(paragraph: &mut PptxParagraph, style: &PptxRunStyle) {
    paragraph.runs.push(PptxRun {
        text: String::new(),
        props: style.run_props(),
        kind: PptxRunKind::Break,
    });
}

fn fill_pptx_inlines(
    paragraph: &mut PptxParagraph,
    inlines: &[Inline],
    style: &PptxRunStyle,
    remaining: &mut usize,
    depth: usize,
) {
    if depth > MAX_NESTING_DEPTH {
        return;
    }
    for inline in inlines {
        if *remaining == 0 {
            break;
        }
        match inline {
            Inline::Text(text) => {
                let clean = sanitize_text(text, true, *remaining);
                *remaining = remaining.saturating_sub(clean.chars().count());
                push_pptx_text(paragraph, &clean, style);
            }
            Inline::Bold(children) => {
                let mut nested = style.clone();
                nested.bold = Some(true);
                fill_pptx_inlines(paragraph, children, &nested, remaining, depth + 1);
            }
            Inline::Italic(children) => {
                let mut nested = style.clone();
                nested.italic = Some(true);
                fill_pptx_inlines(paragraph, children, &nested, remaining, depth + 1);
            }
            Inline::Strikethrough(children) => {
                let mut nested = style.clone();
                nested.strike = true;
                fill_pptx_inlines(paragraph, children, &nested, remaining, depth + 1);
            }
            Inline::Code(text) => {
                let clean = sanitize_text(text, false, *remaining);
                *remaining = remaining.saturating_sub(clean.chars().count());
                let mut nested = style.clone();
                nested.font = Some(PPTX_CODE_FONT.to_string());
                nested.size = style.size.map(|size| size * 0.92);
                nested.color = Some(PPTX_CODE_RGB);
                push_pptx_text(paragraph, &clean, &nested);
            }
            Inline::Link { text, url } => {
                let mut nested = style.clone();
                if let Some(link) = clean_link(url) {
                    nested.link = Some(link);
                    nested.color = Some(PPTX_LINK_RGB);
                }
                fill_pptx_inlines(paragraph, text, &nested, remaining, depth + 1);
            }
            Inline::Image { alt, .. } => {
                let placeholder = image_placeholder(alt);
                let clean = sanitize_text(&placeholder, false, (*remaining).min(512));
                *remaining = remaining.saturating_sub(clean.chars().count());
                let mut nested = style.clone();
                nested.color = Some(PPTX_MUTED_RGB);
                push_pptx_text(paragraph, &clean, &nested);
            }
            Inline::LineBreak => push_pptx_break(paragraph, style),
        }
    }
}

fn split_pptx_paragraph(paragraph: PptxParagraph, max_chars: usize) -> Vec<PptxParagraph> {
    let max_chars = max_chars.max(1);
    if paragraph.char_len() <= max_chars {
        return vec![paragraph];
    }
    let level = paragraph.level;
    let props = paragraph.props.clone();
    let def_props = paragraph.def_props.clone();
    let end_props = paragraph.end_props.clone();
    let new_paragraph = || PptxParagraph {
        level,
        props: props.clone(),
        def_props: def_props.clone(),
        end_props: end_props.clone(),
        runs: Vec::new(),
    };
    let mut out = Vec::new();
    let mut current = new_paragraph();
    let mut count = 0usize;
    for run in paragraph.runs {
        if matches!(run.kind, PptxRunKind::Text) {
            let mut buffer = String::new();
            for ch in run.text.chars() {
                if count >= max_chars {
                    if !buffer.is_empty() {
                        current.runs.push(PptxRun {
                            text: std::mem::take(&mut buffer),
                            props: run.props.clone(),
                            kind: PptxRunKind::Text,
                        });
                    }
                    out.push(std::mem::replace(&mut current, new_paragraph()));
                    count = 0;
                }
                buffer.push(ch);
                count += 1;
            }
            if !buffer.is_empty() {
                current.runs.push(PptxRun {
                    text: buffer,
                    props: run.props,
                    kind: PptxRunKind::Text,
                });
            }
        } else {
            let len = run.char_len();
            if count >= max_chars && !current.runs.is_empty() {
                out.push(std::mem::replace(&mut current, new_paragraph()));
                count = 0;
            }
            current.runs.push(run);
            count += len;
        }
    }
    if !current.runs.is_empty() || out.is_empty() {
        out.push(current);
    }
    out
}

fn pptx_chars_per_line(size: f64, indent: f64) -> usize {
    let available =
        (PPTX_CONTENT_WIDTH - indent.clamp(0.0, (PPTX_CONTENT_WIDTH - 120.0).max(0.0))).max(120.0);
    let char_width = (size * 0.5).max(1.0);
    ((available / char_width).floor() as usize).max(1)
}

fn pptx_max_paragraph_chars(size: f64, indent: f64, space_after: f64) -> usize {
    let line_height = (size * PPTX_LINE_HEIGHT_SCALE).max(1.0);
    let lines_that_fit = ((PPTX_BODY_HEIGHT - space_after) / line_height)
        .floor()
        .max(1.0) as usize;
    let max_lines = lines_that_fit
        .saturating_sub(1)
        .max(1)
        .min(PPTX_MAX_LINES_PER_SLIDE.saturating_sub(2).max(1));
    pptx_chars_per_line(size, indent).saturating_mul(max_lines)
}

fn estimate_pptx_lines(paragraph: &PptxParagraph, size: f64, indent: f64) -> usize {
    let chars = paragraph.char_len();
    if chars == 0 {
        return 1;
    }
    let per_line = pptx_chars_per_line(size, indent);
    chars.div_ceil(per_line).max(1)
}

fn pptx_row_height(row: &[Vec<Inline>], columns: usize, column_width: f64) -> f64 {
    let mut max_lines = 1usize;
    for column in 0..columns {
        let cell = row.get(column).map(Vec::as_slice).unwrap_or(&[]);
        let text = plain_text(cell);
        let chars = text.chars().take(PPTX_MAX_CELL_CHARS).count();
        let usable = (column_width - 10.0).max(12.0);
        let char_width = (PPTX_TABLE_FONT_SIZE * 0.5).max(1.0);
        let per_line = ((usable / char_width).floor() as usize).max(1);
        let lines = if chars == 0 {
            1
        } else {
            chars.div_ceil(per_line).clamp(1, 6)
        };
        max_lines = max_lines.max(lines);
    }
    ((max_lines as f64) * PPTX_TABLE_FONT_SIZE * PPTX_LINE_HEIGHT_SCALE + 8.0)
        .clamp(PPTX_TABLE_ROW_MIN_HEIGHT, PPTX_TABLE_ROW_MAX_HEIGHT)
}

#[derive(Clone, Copy)]
struct PptxBlockContext {
    indent: f64,
    italic: bool,
    color: Option<(u8, u8, u8)>,
    quote: bool,
}

impl Default for PptxBlockContext {
    fn default() -> Self {
        Self {
            indent: 0.0,
            italic: false,
            color: None,
            quote: false,
        }
    }
}

enum PptxSlideItem {
    Text {
        paragraphs: Vec<PptxParagraph>,
        height: f64,
    },
    Table {
        table: Box<PptxTable>,
        height: f64,
        x: f64,
        width: f64,
    },
}

#[derive(Default)]
struct PptxSlideDraft {
    title: Option<PptxParagraph>,
    items: Vec<PptxSlideItem>,
    block_count: usize,
    chars: usize,
    lines: usize,
    height: f64,
}

impl PptxSlideDraft {
    fn is_empty(&self) -> bool {
        self.title.is_none() && self.items.is_empty()
    }

    fn body_height(&self) -> f64 {
        if self.title.is_some() {
            PPTX_BODY_HEIGHT
        } else {
            PPTX_BODY_HEIGHT_NO_TITLE
        }
    }
}

struct PptxBuilder {
    pres: PptxPresentation,
    layout_id: LayoutId,
    slides: Vec<PptxSlideDraft>,
    current: PptxSlideDraft,
    block_budget: usize,
    char_budget: usize,
    slide_limit_hit: bool,
}

impl PptxBuilder {
    fn new(title: Option<&str>) -> Result<Self> {
        let mut pres = PptxPresentation::default();
        let (master, max_id) = PptxPlain.master(pres.slide_size, 0);
        let layout_id = master
            .layouts
            .first()
            .map(|layout| layout.id)
            .ok_or_else(|| parse_error("PPTX master has no layouts"))?;
        if let Some(title) = title.and_then(clean_title) {
            pres.props.title = title;
        }
        pres.masters.push(Arc::new(master));
        pres.next_id = max_id;
        Ok(Self {
            pres,
            layout_id,
            slides: Vec::new(),
            current: PptxSlideDraft::default(),
            block_budget: MAX_BLOCKS,
            char_budget: MAX_TEXT_CHARS,
            slide_limit_hit: false,
        })
    }

    fn can_continue(&self) -> bool {
        !self.slide_limit_hit && self.block_budget > 0 && self.char_budget > 0
    }

    fn flush_current(&mut self) {
        if self.current.is_empty() {
            return;
        }
        if self.slides.len() >= PPTX_MAX_SLIDES {
            self.slide_limit_hit = true;
            self.current = PptxSlideDraft::default();
            return;
        }
        let draft = std::mem::take(&mut self.current);
        self.slides.push(draft);
    }

    fn build_paragraph(
        &mut self,
        inlines: &[Inline],
        style: PptxRunStyle,
        props: PptxParaProps,
        level: u8,
        prefix: Option<&str>,
        max_chars: usize,
    ) -> PptxParagraph {
        let mut remaining = self.char_budget.min(max_chars);
        let initial = remaining;
        let mut paragraph = PptxParagraph {
            level,
            props,
            runs: Vec::new(),
            ..Default::default()
        };
        if let Some(prefix) = prefix {
            let clean = sanitize_text(prefix, false, remaining);
            remaining = remaining.saturating_sub(clean.chars().count());
            push_pptx_text(&mut paragraph, &clean, &style);
        }
        fill_pptx_inlines(&mut paragraph, inlines, &style, &mut remaining, 0);
        paragraph.normalize();
        self.char_budget = self
            .char_budget
            .saturating_sub(initial.saturating_sub(remaining));
        paragraph
    }

    fn push_paragraph_chunks(
        &mut self,
        paragraph: PptxParagraph,
        size: f64,
        indent: f64,
        space_after: f64,
    ) {
        if self.slide_limit_hit || self.block_budget == 0 {
            return;
        }
        let max_chars = pptx_max_paragraph_chars(size, indent, space_after);
        for chunk in split_pptx_paragraph(paragraph, max_chars) {
            let lines = estimate_pptx_lines(&chunk, size, indent);
            let chars = chunk.char_len();
            let height = (lines as f64) * size * PPTX_LINE_HEIGHT_SCALE + space_after;
            self.push_paragraph_chunk(chunk, height, lines, chars);
            if self.slide_limit_hit {
                break;
            }
        }
    }

    fn push_paragraph_chunk(
        &mut self,
        paragraph: PptxParagraph,
        height: f64,
        lines: usize,
        chars: usize,
    ) {
        if self.slide_limit_hit || self.block_budget == 0 {
            return;
        }
        let extends_text = matches!(self.current.items.last(), Some(PptxSlideItem::Text { .. }));
        let extra = if self.current.items.is_empty() || extends_text {
            0.0
        } else {
            PPTX_ITEM_GAP
        };
        let exceeds = self.current.block_count > 0
            && (self.current.block_count >= PPTX_MAX_BLOCKS_PER_SLIDE
                || self.current.chars.saturating_add(chars) > PPTX_MAX_CHARS_PER_SLIDE
                || self.current.lines.saturating_add(lines) > PPTX_MAX_LINES_PER_SLIDE
                || self.current.height + extra + height > self.current.body_height());
        if exceeds {
            self.flush_current();
        }
        let extends_text = matches!(self.current.items.last(), Some(PptxSlideItem::Text { .. }));
        let extra = if self.current.items.is_empty() || extends_text {
            0.0
        } else {
            PPTX_ITEM_GAP
        };
        if let Some(PptxSlideItem::Text {
            paragraphs,
            height: item_height,
        }) = self.current.items.last_mut()
        {
            paragraphs.push(paragraph);
            *item_height += height;
        } else {
            self.current.items.push(PptxSlideItem::Text {
                paragraphs: vec![paragraph],
                height,
            });
        }
        self.current.block_count = self.current.block_count.saturating_add(1);
        self.current.chars = self.current.chars.saturating_add(chars);
        self.current.lines = self.current.lines.saturating_add(lines);
        self.current.height += extra + height;
    }

    fn push_table_item(&mut self, table: PptxTable, height: f64, x: f64, width: f64) {
        if self.slide_limit_hit || self.block_budget == 0 {
            return;
        }
        let extra = if self.current.items.is_empty() {
            0.0
        } else {
            PPTX_ITEM_GAP
        };
        let exceeds = self.current.block_count > 0
            && (self.current.block_count >= PPTX_MAX_BLOCKS_PER_SLIDE
                || self.current.height + extra + height > self.current.body_height());
        if exceeds {
            self.flush_current();
        }
        let extra = if self.current.items.is_empty() {
            0.0
        } else {
            PPTX_ITEM_GAP
        };
        self.current.items.push(PptxSlideItem::Table {
            table: Box::new(table),
            height,
            x,
            width,
        });
        self.current.block_count = self.current.block_count.saturating_add(1);
        self.current.height += extra + height;
    }

    fn build_table_cell(&mut self, inlines: &[Inline], header: bool) -> PptxCell {
        let style = PptxRunStyle::new(PPTX_TABLE_FONT_SIZE, header, false, PPTX_TEXT_RGB);
        let props = PptxParaProps {
            space_after: Some(PptxSpacing::Pts(0.0)),
            ..Default::default()
        };
        let paragraph = self.build_paragraph(inlines, style, props, 0, None, PPTX_MAX_CELL_CHARS);
        let text = PptxTextBody {
            body: PptxBodyProps {
                anchor: Some(PptxAnchor::Middle),
                wrap: Some(true),
                ..Default::default()
            },
            paragraphs: vec![paragraph],
            ..Default::default()
        };
        PptxCell {
            text,
            grid_span: 1,
            row_span: 1,
            ..Default::default()
        }
    }

    fn emit_table(&mut self, headers: &[Vec<Inline>], rows: &[Vec<Vec<Inline>>], ctx_indent: f64) {
        let capped_rows: Vec<&[Vec<Inline>]> = rows
            .iter()
            .take(PPTX_MAX_TABLE_ROWS)
            .map(Vec::as_slice)
            .collect();
        let raw_columns = headers
            .len()
            .max(capped_rows.iter().map(|row| row.len()).max().unwrap_or(0));
        let columns = raw_columns.min(PPTX_MAX_TABLE_COLUMNS);
        if columns == 0 {
            return;
        }
        let has_header = headers
            .iter()
            .take(columns)
            .any(|cell| !plain_text(cell).trim().is_empty());
        if !has_header && capped_rows.is_empty() {
            return;
        }
        let indent = ctx_indent.clamp(0.0, (PPTX_CONTENT_WIDTH - 240.0).max(0.0));
        let table_width = PPTX_CONTENT_WIDTH - indent;
        let column_width = table_width / columns as f64;
        let mut chunks: Vec<(Vec<&[Vec<Inline>]>, f64)> = Vec::new();
        let mut current_rows: Vec<&[Vec<Inline>]> = Vec::new();
        let mut current_height = 0.0f64;
        if has_header {
            let header_height = pptx_row_height(headers, columns, column_width);
            current_rows.push(headers);
            current_height += header_height;
        }
        for row in &capped_rows {
            if self.slide_limit_hit || self.char_budget == 0 {
                break;
            }
            let row_height = pptx_row_height(row, columns, column_width);
            let overflows = !current_rows.is_empty()
                && (current_rows.len() >= PPTX_MAX_TABLE_ROWS_PER_SHAPE
                    || current_height + row_height > PPTX_TABLE_CHUNK_HEIGHT);
            if overflows {
                chunks.push((std::mem::take(&mut current_rows), current_height));
                current_height = 0.0;
                if has_header {
                    let header_height = pptx_row_height(headers, columns, column_width);
                    current_rows.push(headers);
                    current_height += header_height;
                }
            }
            current_rows.push(row);
            current_height += row_height;
        }
        if !current_rows.is_empty() {
            chunks.push((current_rows, current_height));
        }
        for (chunk_rows, chunk_height) in chunks {
            if self.slide_limit_hit || self.char_budget == 0 {
                break;
            }
            let mut table = PptxTable {
                cols: vec![column_width; columns],
                style: "medium2-accent1".to_string(),
                first_row: has_header,
                band_row: true,
                ..Default::default()
            };
            for (row_index, row) in chunk_rows.iter().enumerate() {
                let header = has_header && row_index == 0;
                let mut cells = Vec::with_capacity(columns);
                for column in 0..columns {
                    let inlines = row.get(column).map(Vec::as_slice).unwrap_or(&[]);
                    cells.push(self.build_table_cell(inlines, header));
                }
                let row_height = pptx_row_height(row, columns, column_width);
                table.rows.push(PptxRow {
                    height: row_height,
                    cells,
                });
            }
            let x = PPTX_MARGIN_X + indent;
            self.push_table_item(table, chunk_height, x, table_width);
        }
    }

    fn convert_list(
        &mut self,
        ordered: bool,
        start: Option<u64>,
        items: &[Vec<Block>],
        ctx: PptxBlockContext,
        depth: usize,
    ) {
        if depth > MAX_NESTING_DEPTH {
            return;
        }
        let start_index = start.unwrap_or(1);
        for (index, item) in items.iter().enumerate() {
            if !self.can_continue() {
                break;
            }
            self.block_budget = self.block_budget.saturating_sub(1);
            let marker = if ordered {
                format!("{}. ", start_index.saturating_add(index as u64))
            } else {
                "• ".to_string()
            };
            let level = u8::try_from(depth.min(8)).unwrap_or(8);
            let color = ctx.color.unwrap_or(PPTX_TEXT_RGB);
            let style = PptxRunStyle::new(PPTX_BODY_FONT_SIZE, false, ctx.italic, color);
            let props = pptx_paragraph_props(ctx.indent, 2.0, None, true);
            let (first_inlines, remaining): (&[Inline], &[Block]) = match item.first() {
                Some(Block::Paragraph(inlines)) => (inlines.as_slice(), &item[1..]),
                _ => (&[], item.as_slice()),
            };
            let paragraph = self.build_paragraph(
                first_inlines,
                style,
                props,
                level,
                Some(&marker),
                MAX_TEXT_CHARS,
            );
            if !paragraph.runs.is_empty() {
                let estimate_indent = ctx.indent + PPTX_LIST_INDENT;
                self.push_paragraph_chunks(paragraph, PPTX_BODY_FONT_SIZE, estimate_indent, 2.0);
            }
            let content_ctx = PptxBlockContext {
                indent: (ctx.indent + PPTX_LIST_INDENT).min((PPTX_CONTENT_WIDTH - 160.0).max(0.0)),
                ..ctx
            };
            self.convert_blocks(remaining, content_ctx, depth + 1);
        }
    }

    fn convert_blocks(&mut self, blocks: &[Block], ctx: PptxBlockContext, depth: usize) {
        if depth > MAX_NESTING_DEPTH {
            return;
        }
        for block in blocks {
            if !self.can_continue() {
                break;
            }
            self.block_budget = self.block_budget.saturating_sub(1);
            match block {
                Block::Heading { level, inlines } => {
                    if *level <= 2 && depth == 0 && !ctx.quote {
                        let style =
                            PptxRunStyle::new(PPTX_TITLE_SIZE, true, false, PPTX_HEADING_RGB);
                        let props = PptxParaProps {
                            space_after: Some(PptxSpacing::Pts(0.0)),
                            ..Default::default()
                        };
                        let paragraph = self.build_paragraph(
                            inlines,
                            style,
                            props,
                            0,
                            None,
                            PPTX_MAX_TITLE_CHARS,
                        );
                        if paragraph.runs.is_empty() {
                            continue;
                        }
                        if !self.current.is_empty() {
                            self.flush_current();
                        }
                        self.current.title = Some(paragraph);
                        continue;
                    }
                    let size = match *level {
                        1 | 2 => 24.0,
                        3 => 22.0,
                        4 => 20.0,
                        5 => 19.0,
                        _ => 18.0,
                    };
                    let color = ctx.color.unwrap_or(PPTX_HEADING_RGB);
                    let style = PptxRunStyle::new(size, true, ctx.italic, color);
                    let props = pptx_paragraph_props(ctx.indent, 4.0, None, false);
                    let prefix = ctx.quote.then_some("> ");
                    let paragraph =
                        self.build_paragraph(inlines, style, props, 0, prefix, MAX_TEXT_CHARS);
                    if paragraph.runs.is_empty() {
                        continue;
                    }
                    self.push_paragraph_chunks(paragraph, size, ctx.indent, 4.0);
                }
                Block::Paragraph(inlines) => {
                    let color = ctx.color.unwrap_or(PPTX_TEXT_RGB);
                    let style = PptxRunStyle::new(PPTX_BODY_FONT_SIZE, false, ctx.italic, color);
                    let props =
                        pptx_paragraph_props(ctx.indent, PPTX_BODY_SPACE_AFTER, None, false);
                    let prefix = ctx.quote.then_some("> ");
                    let paragraph =
                        self.build_paragraph(inlines, style, props, 0, prefix, MAX_TEXT_CHARS);
                    if paragraph.runs.is_empty() {
                        continue;
                    }
                    self.push_paragraph_chunks(
                        paragraph,
                        PPTX_BODY_FONT_SIZE,
                        ctx.indent,
                        PPTX_BODY_SPACE_AFTER,
                    );
                }
                Block::CodeBlock { code, .. } => {
                    let cap = self
                        .char_budget
                        .min(MAX_CODE_CHARS)
                        .min(PPTX_MAX_CODE_CHARS);
                    if cap == 0 {
                        continue;
                    }
                    let sanitized = sanitize_code(code, cap);
                    self.char_budget = self.char_budget.saturating_sub(sanitized.chars().count());
                    if sanitized.is_empty() && code.is_empty() {
                        continue;
                    }
                    let indent =
                        (ctx.indent + 12.0).clamp(0.0, (PPTX_CONTENT_WIDTH - 120.0).max(0.0));
                    let mut style =
                        PptxRunStyle::new(PPTX_CODE_FONT_SIZE, false, false, PPTX_CODE_RGB);
                    style.font = Some(PPTX_CODE_FONT.to_string());
                    let props = pptx_paragraph_props(indent, 0.0, None, false);
                    let mut emitted = 0usize;
                    for line in sanitized.split('\n') {
                        if emitted >= PPTX_MAX_CODE_LINES || self.slide_limit_hit {
                            break;
                        }
                        if line.is_empty() {
                            let paragraph = PptxParagraph {
                                props: props.clone(),
                                ..Default::default()
                            };
                            self.push_paragraph_chunks(paragraph, PPTX_CODE_FONT_SIZE, indent, 0.0);
                            emitted += 1;
                            continue;
                        }
                        let mut chunk = String::new();
                        let mut chunk_chars = 0usize;
                        for ch in line.chars() {
                            if chunk_chars >= PPTX_MAX_CODE_LINE_CHARS {
                                let mut paragraph = PptxParagraph {
                                    props: props.clone(),
                                    ..Default::default()
                                };
                                push_pptx_text(&mut paragraph, &chunk, &style);
                                self.push_paragraph_chunks(
                                    paragraph,
                                    PPTX_CODE_FONT_SIZE,
                                    indent,
                                    0.0,
                                );
                                emitted += 1;
                                chunk.clear();
                                chunk_chars = 0;
                                if emitted >= PPTX_MAX_CODE_LINES || self.slide_limit_hit {
                                    break;
                                }
                            }
                            chunk.push(ch);
                            chunk_chars += 1;
                        }
                        if !chunk.is_empty()
                            && emitted < PPTX_MAX_CODE_LINES
                            && !self.slide_limit_hit
                        {
                            let mut paragraph = PptxParagraph {
                                props: props.clone(),
                                ..Default::default()
                            };
                            push_pptx_text(&mut paragraph, &chunk, &style);
                            self.push_paragraph_chunks(paragraph, PPTX_CODE_FONT_SIZE, indent, 0.0);
                            emitted += 1;
                        }
                    }
                }
                Block::List {
                    ordered,
                    start,
                    items,
                } => {
                    self.convert_list(*ordered, *start, items, ctx, depth + 1);
                }
                Block::BlockQuote(children) => {
                    let quote_ctx = PptxBlockContext {
                        indent: (ctx.indent + PPTX_QUOTE_INDENT)
                            .min((PPTX_CONTENT_WIDTH - 160.0).max(0.0)),
                        italic: true,
                        color: Some(ctx.color.unwrap_or(PPTX_QUOTE_RGB)),
                        quote: true,
                    };
                    self.convert_blocks(children, quote_ctx, depth + 1);
                }
                Block::Table { headers, rows, .. } => {
                    self.emit_table(headers, rows, ctx.indent);
                }
                Block::Image { alt, .. } => {
                    let placeholder = image_placeholder(alt);
                    let style =
                        PptxRunStyle::new(PPTX_BODY_FONT_SIZE, false, false, PPTX_MUTED_RGB);
                    let props =
                        pptx_paragraph_props(ctx.indent, PPTX_BODY_SPACE_AFTER, None, false);
                    let prefix = ctx.quote.then_some("> ");
                    let paragraph = self.build_paragraph(
                        &[Inline::Text(placeholder)],
                        style,
                        props,
                        0,
                        prefix,
                        MAX_TEXT_CHARS,
                    );
                    if paragraph.runs.is_empty() {
                        continue;
                    }
                    self.push_paragraph_chunks(
                        paragraph,
                        PPTX_BODY_FONT_SIZE,
                        ctx.indent,
                        PPTX_BODY_SPACE_AFTER,
                    );
                }
                Block::ThematicBreak => {
                    let style =
                        PptxRunStyle::new(PPTX_BODY_FONT_SIZE, false, false, PPTX_MUTED_RGB);
                    let props = pptx_paragraph_props(
                        ctx.indent,
                        PPTX_BODY_SPACE_AFTER,
                        Some(PptxAlign::Center),
                        false,
                    );
                    let paragraph = self.build_paragraph(
                        &[Inline::Text("────────".to_string())],
                        style,
                        props,
                        0,
                        None,
                        32,
                    );
                    if paragraph.runs.is_empty() {
                        continue;
                    }
                    self.push_paragraph_chunks(
                        paragraph,
                        PPTX_BODY_FONT_SIZE,
                        ctx.indent,
                        PPTX_BODY_SPACE_AFTER,
                    );
                }
            }
        }
    }

    fn finish(mut self) -> Result<Vec<u8>> {
        self.flush_current();
        if self.slides.is_empty() {
            self.slides.push(PptxSlideDraft::default());
        }
        let drafts = std::mem::take(&mut self.slides);
        let layout_id = self.layout_id;
        for (index, draft) in drafts.into_iter().enumerate() {
            let slide_id = self
                .pres
                .alloc_id()
                .ok_or_else(|| parse_error("PPTX id space exhausted"))?;
            let mut shapes = Vec::new();
            let has_title = draft.title.is_some();
            let body_top = if has_title {
                PPTX_BODY_TOP
            } else {
                PPTX_BODY_TOP_NO_TITLE
            };
            if let Some(title) = draft.title {
                let shape_id = self
                    .pres
                    .alloc_id()
                    .ok_or_else(|| parse_error("PPTX id space exhausted"))?;
                let mut title_paragraph = title;
                title_paragraph.normalize();
                shapes.push(PptxShape {
                    id: PptxShapeId(shape_id),
                    name: "Title".to_string(),
                    xfrm: Some(PptxXfrm::new(
                        PPTX_MARGIN_X,
                        PPTX_TITLE_Y,
                        PPTX_CONTENT_WIDTH,
                        PPTX_TITLE_HEIGHT,
                    )),
                    kind: PptxShapeKind::Shape,
                    ph: Some(PptxPlaceholder {
                        kind: PhType::Title,
                        ..Default::default()
                    }),
                    text: Some(pptx_text_body(vec![title_paragraph])),
                    ..Default::default()
                });
            }
            let mut y = body_top;
            for (item_index, item) in draft.items.into_iter().enumerate() {
                if item_index > 0 {
                    y += PPTX_ITEM_GAP;
                }
                match item {
                    PptxSlideItem::Text { paragraphs, height } => {
                        let shape_id = self
                            .pres
                            .alloc_id()
                            .ok_or_else(|| parse_error("PPTX id space exhausted"))?;
                        let shape_height = height.max(1.0);
                        shapes.push(PptxShape {
                            id: PptxShapeId(shape_id),
                            name: format!("Content {}", item_index + 1),
                            xfrm: Some(PptxXfrm::new(
                                PPTX_MARGIN_X,
                                y,
                                PPTX_CONTENT_WIDTH,
                                shape_height,
                            )),
                            kind: PptxShapeKind::Shape,
                            text_box: true,
                            text: Some(pptx_text_body(paragraphs)),
                            ..Default::default()
                        });
                        y += shape_height;
                    }
                    PptxSlideItem::Table {
                        table,
                        height,
                        x,
                        width,
                    } => {
                        let shape_id = self
                            .pres
                            .alloc_id()
                            .ok_or_else(|| parse_error("PPTX id space exhausted"))?;
                        let shape_height = height.max(1.0);
                        shapes.push(PptxShape {
                            id: PptxShapeId(shape_id),
                            name: format!("Table {}", item_index + 1),
                            xfrm: Some(PptxXfrm::new(x, y, width, shape_height)),
                            kind: PptxShapeKind::Table(*table),
                            ..Default::default()
                        });
                        y += shape_height;
                    }
                }
            }
            self.pres.slides.push(Arc::new(PptxSlide {
                id: SlideId(slide_id),
                layout: layout_id,
                name: format!("Slide {}", index + 1),
                shapes,
                ..Default::default()
            }));
        }
        self.pres.fix_next_id();
        if let Some(problem) = self.pres.validate().into_iter().next() {
            return Err(parse_error(format!("PPTX model invalid: {problem}")));
        }
        craft_pptx::export(&self.pres, &PptxPlain)
            .map_err(|err| parse_error(format!("PPTX write failed: {err}")))
    }
}

/// Exports a shared-IR document to a PPTX package using `craft-pptx`.
///
/// Headings of level 1–2 start a slide and become its title placeholder; lower
/// heading levels are rendered as bold larger body paragraphs. Body text keeps
/// bold/italic/strikethrough runs, monospace inline code and links; lists use
/// text markers with paragraph indentation, block quotes are italic indented
/// paragraphs prefixed with `> `, code blocks are smaller monospace paragraphs,
/// thematic breaks become a `────────` paragraph, and images (both block and
/// inline) become `[Image: alt]` placeholders. Slides split at headings and
/// when estimated block/character/line/height limits are reached; tables use
/// `ShapeKind::Table` with a bold header row (horizontal cell spans are
/// flattened to sequential cells) and split across slides when tall.
/// Document `title` is stored in the core properties. `base_dir` is accepted
/// for API symmetry with PDF/DOCX export but images are always placeholders.
/// No external tools are required; inputs and output are bounded.
pub fn document_to_pptx(
    doc: &Document,
    title: Option<&str>,
    _base_dir: Option<&Path>,
) -> Result<Vec<u8>> {
    let mut builder = PptxBuilder::new(title)?;
    builder.convert_blocks(&doc.blocks, PptxBlockContext::default(), 0);
    builder.finish()
}

// ---------------------------------------------------------------------------
// XLSX export
// ---------------------------------------------------------------------------

const MAX_XLSX_SHEETS: usize = 20;
const MAX_EXPORT_ROWS: usize = 2_000;
const MAX_EXPORT_COLUMNS: usize = 100;
const MAX_EXPORT_CELL_CHARS: usize = 32_767;
const MAX_XLSX_SHEET_NAME_CHARS: usize = 31;

fn cap_cell_text(text: &str) -> String {
    text.chars().take(MAX_EXPORT_CELL_CHARS).collect()
}

fn table_rows_capped(headers: &[Vec<Inline>], rows: &[Vec<Vec<Inline>>]) -> Vec<Vec<String>> {
    let mut out = Vec::new();
    if !headers.is_empty() {
        let header_cells = headers
            .iter()
            .take(MAX_EXPORT_COLUMNS)
            .map(|cell| cap_cell_text(&plain_text(cell)))
            .collect();
        out.push(header_cells);
    }
    for row in rows {
        if out.len() >= MAX_EXPORT_ROWS {
            break;
        }
        out.push(
            row.iter()
                .take(MAX_EXPORT_COLUMNS)
                .map(|cell| cap_cell_text(&plain_text(cell)))
                .collect(),
        );
    }
    out
}

fn normalize_table_rows(mut rows: Vec<Vec<String>>) -> Vec<Vec<String>> {
    let columns = rows
        .iter()
        .map(Vec::len)
        .max()
        .unwrap_or(0)
        .min(MAX_EXPORT_COLUMNS);
    if columns == 0 {
        return Vec::new();
    }
    for row in &mut rows {
        row.truncate(columns);
        row.resize(columns, String::new());
    }
    rows
}

fn collect_text_lines(doc: &Document) -> Vec<String> {
    fn walk(blocks: &[Block], lines: &mut Vec<String>) {
        if lines.len() >= MAX_EXPORT_ROWS {
            return;
        }
        for block in blocks {
            if lines.len() >= MAX_EXPORT_ROWS {
                return;
            }
            match block {
                Block::Heading { inlines, .. } | Block::Paragraph(inlines) => {
                    lines.push(cap_cell_text(&plain_text(inlines)));
                }
                Block::CodeBlock { code, .. } => {
                    for line in code.lines() {
                        if lines.len() >= MAX_EXPORT_ROWS {
                            break;
                        }
                        lines.push(cap_cell_text(line));
                    }
                }
                Block::List { items, .. } => {
                    for item in items {
                        walk(item, lines);
                        if lines.len() >= MAX_EXPORT_ROWS {
                            return;
                        }
                    }
                }
                Block::BlockQuote(children) => walk(children, lines),
                Block::Table { .. } | Block::Image { .. } | Block::ThematicBreak => {}
            }
        }
    }
    let mut lines = Vec::new();
    walk(&doc.blocks, &mut lines);
    lines
}

fn collect_table_sheets(doc: &Document) -> Vec<(Option<String>, Vec<Vec<String>>)> {
    let mut tables = Vec::new();
    let mut heading: Option<String> = None;
    for block in &doc.blocks {
        match block {
            Block::Heading { inlines, .. } => {
                heading = Some(plain_text(inlines));
            }
            Block::Table { headers, rows, .. } => {
                let rows = normalize_table_rows(table_rows_capped(headers, rows));
                tables.push((heading.clone(), rows));
            }
            _ => {}
        }
    }
    tables
}

fn xml_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\r' => out.push_str("&#13;"),
            '\t' | '\n' => out.push(ch),
            ch if (ch as u32) < 0x20 => {}
            '\u{FFFE}' | '\u{FFFF}' => {}
            other => out.push(other),
        }
    }
    out
}

fn column_letters(mut index: usize) -> String {
    let mut letters = Vec::new();
    index += 1;
    while index > 0 {
        let remainder = (index - 1) % 26;
        letters.push((b'A' + remainder as u8) as char);
        index = (index - 1) / 26;
    }
    letters.iter().rev().collect()
}

fn sanitize_sheet_name(raw: &str, fallback: &str) -> String {
    let mut cleaned = String::new();
    for ch in raw.chars() {
        match ch {
            '[' | ']' | ':' | '*' | '?' | '/' | '\\' => cleaned.push(' '),
            ch if ch.is_control() => cleaned.push(' '),
            other => cleaned.push(other),
        }
    }
    let trimmed = cleaned.trim().trim_matches('\'').trim();
    let limited: String = trimmed.chars().take(MAX_XLSX_SHEET_NAME_CHARS).collect();
    let result = limited.trim().trim_matches('\'').trim();
    if result.is_empty() {
        fallback.to_string()
    } else {
        result.to_string()
    }
}

fn unique_sheet_name(base: &str, used: &mut Vec<String>) -> String {
    let mut candidate = base.to_string();
    let mut suffix = 2u32;
    loop {
        let lower = candidate.to_lowercase();
        if !used.iter().any(|name| name.to_lowercase() == lower) {
            used.push(candidate.clone());
            return candidate;
        }
        let suffix_text = format!(" {suffix}");
        let max_base = MAX_XLSX_SHEET_NAME_CHARS
            .saturating_sub(suffix_text.chars().count())
            .max(1);
        let truncated: String = base.chars().take(max_base).collect();
        candidate = format!("{}{suffix_text}", truncated.trim_end());
        suffix += 1;
    }
}

fn worksheet_xml(rows: &[Vec<String>], bold_first_row: bool) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">",
    );
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    if columns > 0 && !rows.is_empty() {
        let mut widths = vec![0usize; columns];
        for row in rows {
            for (column, cell) in row.iter().enumerate() {
                if column < widths.len() {
                    widths[column] = widths[column].max(cell.chars().count());
                }
            }
        }
        xml.push_str("<cols>");
        for (column, width) in widths.iter().enumerate() {
            let width = ((*width as f64) + 2.0).clamp(8.0, 60.0);
            let _ = write!(
                xml,
                "<col min=\"{}\" max=\"{}\" width=\"{width:.1}\" customWidth=\"1\"/>",
                column + 1,
                column + 1
            );
        }
        xml.push_str("</cols>");
    }
    xml.push_str("<sheetData>");
    for (row_index, row) in rows.iter().enumerate() {
        let row_number = row_index + 1;
        let _ = write!(xml, "<row r=\"{row_number}\">");
        for (column_index, cell) in row.iter().enumerate() {
            if cell.is_empty() {
                continue;
            }
            let reference = format!("{}{}", column_letters(column_index), row_number);
            let style = if bold_first_row && row_index == 0 {
                " s=\"1\""
            } else {
                ""
            };
            let _ = write!(
                xml,
                "<c r=\"{reference}\" t=\"inlineStr\"{style}><is><t xml:space=\"preserve\">{}</t></is></c>",
                xml_escape(cell)
            );
        }
        xml.push_str("</row>");
    }
    xml.push_str("</sheetData></worksheet>");
    xml
}

const XLSX_STYLES_XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
<styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">\
<fonts count=\"2\"><font><sz val=\"11\"/><name val=\"Calibri\"/></font><font><b/><sz val=\"11\"/><name val=\"Calibri\"/></font></fonts>\
<fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill></fills>\
<borders count=\"1\"><border><left/><right/><top/><bottom/><diagonal/></border></borders>\
<cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>\
<cellXfs count=\"2\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/><xf numFmtId=\"0\" fontId=\"1\" fillId=\"0\" borderId=\"0\" xfId=\"0\" applyFont=\"1\"/></cellXfs>\
<cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles>\
</styleSheet>";

fn zip_export_error(err: zip::result::ZipError) -> CoreError {
    CoreError::Io(std::io::Error::other(err.to_string()))
}

fn write_zip_entry(
    writer: &mut ZipWriter<Cursor<Vec<u8>>>,
    name: &str,
    content: &str,
) -> Result<()> {
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    writer.start_file(name, options).map_err(zip_export_error)?;
    writer.write_all(content.as_bytes())?;
    Ok(())
}

/// Exports a shared-IR document to a minimal XLSX workbook using inline
/// strings (no `sharedStrings` part).
///
/// Each top-level table becomes a worksheet named from the nearest preceding
/// heading (sanitized for Excel: at most 31 characters, no `[]:*?/\\`, and
/// unique names get numeric suffixes) or `SheetN` when no heading applies;
/// nested tables inside lists or quotes are not exported. Horizontal cell spans
/// are flattened to sequential cells. The header row of each table uses the
/// bold style (`cellXfs` index 1), and the first row's
/// cells also carry inline strings with `xml:space="preserve"`. Documents
/// without top-level tables produce one `Sheet1` whose rows contain the text
/// of headings, paragraphs, code lines, list items, and block quotes in
/// column A; an empty document produces an empty `Sheet1`. Inputs are capped
/// at 20 sheets, 2,000 rows per sheet (including the header row), 100 columns,
/// and 32,767 characters per cell. `title` is accepted for API symmetry with
/// the other exporters. No external tools are required.
pub fn document_to_xlsx(doc: &Document, _title: Option<&str>) -> Result<Vec<u8>> {
    let tables = collect_table_sheets(doc);
    let mut sheets: Vec<(String, Vec<Vec<String>>, bool)> = Vec::new();
    let mut used_names: Vec<String> = Vec::new();
    if tables.is_empty() {
        let rows: Vec<Vec<String>> = collect_text_lines(doc)
            .into_iter()
            .map(|line| vec![line])
            .collect();
        sheets.push(("Sheet1".to_string(), rows, false));
    } else {
        for (index, (heading, rows)) in tables.into_iter().take(MAX_XLSX_SHEETS).enumerate() {
            let fallback = format!("Sheet{}", index + 1);
            let base = match heading {
                Some(text) => sanitize_sheet_name(&text, &fallback),
                None => fallback,
            };
            let name = unique_sheet_name(&base, &mut used_names);
            sheets.push((name, rows, true));
        }
    }

    let mut content_types = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>\
         <Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>",
    );
    for index in 0..sheets.len() {
        let _ = write!(
            content_types,
            "<Override PartName=\"/xl/worksheets/sheet{}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>",
            index + 1
        );
    }
    content_types.push_str("</Types>");

    let mut workbook = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" \
         xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets>",
    );
    for (index, (name, _, _)) in sheets.iter().enumerate() {
        let _ = write!(
            workbook,
            "<sheet name=\"{}\" sheetId=\"{}\" r:id=\"rId{}\"/>",
            xml_escape(name),
            index + 1,
            index + 1
        );
    }
    workbook.push_str("</sheets></workbook>");

    let mut workbook_rels = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
         <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    );
    for index in 0..sheets.len() {
        let _ = write!(
            workbook_rels,
            "<Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{}.xml\"/>",
            index + 1,
            index + 1
        );
    }
    let _ = write!(
        workbook_rels,
        "<Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/></Relationships>",
        sheets.len() + 1
    );

    let root_rels = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n\
        <Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
        <Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>";

    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    write_zip_entry(&mut writer, "[Content_Types].xml", &content_types)?;
    write_zip_entry(&mut writer, "_rels/.rels", root_rels)?;
    write_zip_entry(&mut writer, "xl/workbook.xml", &workbook)?;
    write_zip_entry(&mut writer, "xl/_rels/workbook.xml.rels", &workbook_rels)?;
    write_zip_entry(&mut writer, "xl/styles.xml", XLSX_STYLES_XML)?;
    for (index, (_, rows, bold_first_row)) in sheets.iter().enumerate() {
        let xml = worksheet_xml(rows, *bold_first_row);
        let path = format!("xl/worksheets/sheet{}.xml", index + 1);
        write_zip_entry(&mut writer, &path, &xml)?;
    }
    let cursor = writer.finish().map_err(zip_export_error)?;
    Ok(cursor.into_inner())
}

// ---------------------------------------------------------------------------
// CSV export
// ---------------------------------------------------------------------------

fn csv_field(value: &str) -> String {
    let needs_quotes = value.contains([',', '"', '\n', '\r']);
    if !needs_quotes {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

fn csv_row_line(row: &[String]) -> String {
    row.iter()
        .map(|cell| csv_field(cell))
        .collect::<Vec<_>>()
        .join(",")
}

/// Exports a shared-IR document to RFC 4180 CSV bytes (UTF-8 with a leading
/// BOM for Excel compatibility; the BOM is omitted for an empty document).
///
/// Each top-level table is written with its header row followed by data rows,
/// fields quoted when they contain commas, double quotes, CR, or LF (embedded
/// quotes doubled), records terminated by CRLF, and multiple tables separated
/// by one empty line. Horizontal cell spans are flattened to sequential
/// fields. Tables are capped like XLSX export (2,000 rows including
/// the header, 100 columns, 32,767 characters per cell) and nested tables
/// inside lists/quotes are ignored. Documents without top-level tables are
/// written as single-column rows from headings, paragraphs, code lines, list
/// items, and block quotes. An empty document produces no bytes.
pub fn document_to_csv(doc: &Document) -> Result<Vec<u8>> {
    let tables = collect_table_sheets(doc);
    let mut lines: Vec<String> = Vec::new();
    if tables.is_empty() {
        for line in collect_text_lines(doc) {
            lines.push(csv_field(&line));
        }
    } else {
        let mut first_table = true;
        for (_, rows) in tables {
            if rows.is_empty() {
                continue;
            }
            if !first_table {
                lines.push(String::new());
            }
            first_table = false;
            for row in &rows {
                lines.push(csv_row_line(row));
            }
        }
    }
    if lines.is_empty() {
        return Ok(Vec::new());
    }
    let mut output = String::new();
    for line in &lines {
        output.push_str(line);
        output.push_str("\r\n");
    }
    let mut bytes = Vec::with_capacity(3 + output.len());
    bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    bytes.extend_from_slice(output.as_bytes());
    Ok(bytes)
}
