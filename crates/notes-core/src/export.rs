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

use crate::document::{Block, Document, Inline, plain_text};
use crate::error::{CoreError, Result};
use crate::pdf_edit::{
    FontDescriptorMetrics, build_glyph_hex, build_to_unicode_cmap, build_width_array,
    font_descriptor_metrics, format_pdf_number, map_glyph, pdf_utf16_string,
};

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
        rows: &[Vec<Vec<Inline>>],
        columns: usize,
        available: f32,
        has_header: bool,
    ) -> Vec<f32> {
        let pad = 4.0f32;
        let min_col = 32.0f32;
        let mut desired = Vec::with_capacity(columns);
        for column in 0..columns {
            let mut max_width = 0.0f32;
            if has_header && let Some(cell) = headers.get(column) {
                let text = sanitize_text(&plain_text(cell), false, MAX_TEXT_CHARS);
                max_width = max_width.max(self.fonts.text_width(FaceKind::Bold, 9.0, &text));
            }
            for row in rows {
                if let Some(cell) = row.get(column) {
                    let text = sanitize_text(&plain_text(cell), false, MAX_TEXT_CHARS);
                    max_width = max_width.max(self.fonts.text_width(FaceKind::Regular, 9.0, &text));
                }
            }
            desired.push((max_width + 2.0 * pad).clamp(min_col, available.max(min_col)));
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
        cells: &[&[Inline]],
        widths: &[f32],
        header: bool,
    ) -> Vec<Vec<Vec<StyledSpan>>> {
        let pad_h = 4.0f32;
        cells
            .iter()
            .enumerate()
            .map(|(column, inlines)| {
                let width = widths.get(column).copied().unwrap_or(32.0);
                let max_width = (width - 2.0 * pad_h).max(10.0);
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
            })
            .collect()
    }

    fn emit_table_row(
        &mut self,
        cell_lines: &[Vec<Vec<StyledSpan>>],
        widths: &[f32],
        header: bool,
        indent: f32,
    ) {
        let total_lines = cell_lines.iter().map(Vec::len).max().unwrap_or(0).max(1);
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
            for (column, width) in widths.iter().enumerate() {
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
                if column + 1 == widths.len()
                    && let Some(page) = self.pages.last_mut()
                {
                    page.push(Op::Line {
                        x1: x_cursor + width,
                        y1: row_y,
                        x2: x_cursor + width,
                        y2: row_y + height,
                        color: TABLE_BORDER,
                        width: 0.5,
                    });
                }
                if let Some(cell) = cell_lines.get(column) {
                    for line_offset in 0..segment_lines {
                        if let Some(spans) = cell.get(start + line_offset) {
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
            self.y = row_y + height;
            start = end;
            if start < total_lines {
                self.new_page();
            }
        }
    }

    fn layout_table(&mut self, headers: &[Vec<Inline>], rows: &[Vec<Vec<Inline>>], indent: f32) {
        let available = (CONTENT_WIDTH - indent).max(40.0);
        let mut columns = headers
            .len()
            .max(rows.iter().map(Vec::len).max().unwrap_or(0));
        let width_cap = ((available / 32.0).floor() as usize).max(1);
        columns = columns.min(MAX_TABLE_COLUMNS).min(width_cap);
        if columns == 0 {
            return;
        }
        let has_header = headers.iter().take(columns).any(|cell| !cell.is_empty());
        let widths = self.table_column_widths(headers, rows, columns, available, has_header);
        let header_cells: Vec<&[Inline]> = (0..columns)
            .map(|column| headers.get(column).map(Vec::as_slice).unwrap_or(&[][..]))
            .collect();
        let header_lines = if has_header {
            Some(self.table_row_lines(&header_cells, &widths, true))
        } else {
            None
        };
        if self.y > MARGIN + 0.01 {
            self.y += 4.0;
        }
        if let Some(header_lines) = &header_lines {
            let header_height =
                (header_lines.iter().map(Vec::len).max().unwrap_or(0).max(1) as f32) * 12.0 + 8.0;
            self.ensure_space(header_height.min(120.0));
            if self.page_limit_hit {
                return;
            }
            self.emit_table_row(header_lines, &widths, true, indent);
        }
        for row in rows {
            if self.page_limit_hit {
                break;
            }
            let cells: Vec<&[Inline]> = (0..columns)
                .map(|column| row.get(column).map(Vec::as_slice).unwrap_or(&[][..]))
                .collect();
            let lines = self.table_row_lines(&cells, &widths, false);
            let row_height =
                (lines.iter().map(Vec::len).max().unwrap_or(0).max(1) as f32) * 12.0 + 8.0;
            if self.y + row_height > CONTENT_BOTTOM && self.y > MARGIN + 0.01 {
                self.new_page();
                if self.page_limit_hit {
                    break;
                }
                if let Some(header_lines) = &header_lines {
                    self.emit_table_row(header_lines, &widths, true, indent);
                }
            }
            self.emit_table_row(&lines, &widths, false, indent);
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
                Block::Table { headers, rows } => {
                    self.layout_table(headers, rows, indent);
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

fn docx_clean_title(title: &str) -> Option<String> {
    let clean: String = title
        .chars()
        .filter(|ch| !ch.is_control())
        .take(500)
        .collect();
    let clean = clean.trim();
    (!clean.is_empty()).then(|| clean.to_string())
}

fn docx_clean_link(url: &str) -> Option<String> {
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
        if let Some(title) = title.and_then(docx_clean_title) {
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
                    if let Some(link) = docx_clean_link(url) {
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

    fn table(
        &mut self,
        headers: &[Vec<Inline>],
        rows: &[Vec<Vec<Inline>>],
        indent: f32,
        props: &CharProps,
    ) -> Option<Table> {
        let raw_columns = headers
            .len()
            .max(rows.iter().map(Vec::len).max().unwrap_or(0));
        let columns = raw_columns.min(MAX_TABLE_COLUMNS);
        if columns == 0 {
            return None;
        }
        let available = (DOCX_IMAGE_MAX_WIDTH - indent).clamp(120.0, DOCX_IMAGE_MAX_WIDTH);
        let width = (available / columns as f32).max(24.0);
        let mut word_rows: Vec<Row> = Vec::new();
        let has_header = headers.iter().take(columns).any(|cell| !cell.is_empty());
        if has_header && self.paragraph_budget > 0 {
            let mut cells = Vec::with_capacity(columns);
            for column in 0..columns {
                let inlines = headers.get(column).map(Vec::as_slice).unwrap_or(&[]);
                cells.push(self.table_cell(inlines, true, props, width));
            }
            word_rows.push(Row {
                props: RowProps {
                    header: true,
                    ..Default::default()
                },
                cells,
                ..Default::default()
            });
        }
        for row in rows.iter().take(DOCX_MAX_TABLE_ROWS) {
            if self.paragraph_budget == 0 || self.block_budget == 0 {
                break;
            }
            let mut cells = Vec::with_capacity(columns);
            for column in 0..columns {
                let inlines = row.get(column).map(Vec::as_slice).unwrap_or(&[]);
                cells.push(self.table_cell(inlines, false, props, width));
            }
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
                Block::Table { headers, rows } => {
                    if let Some(table) = self.table(headers, rows, indent, base_props) {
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
/// built-in `TableGrid` style with a bold header row, and thematic breaks become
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
