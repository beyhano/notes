//! In-place PDF editing: page operations, annotations, text stamping,
//! merging, and atomic save.
//!
//! Editing uses `lopdf` for page-tree, annotation, and content manipulation.
//! Text stamping embeds the bundled Noto Sans TrueType font as a Type0 font
//! with a ToUnicode CMap so stamped text is visible, selectable, and
//! extractable. Merging deep-copies the source page object graphs in-process
//! with `lopdf` (preserving annotations, resources, and app stamp metadata),
//! falling back to Poppler's `pdfunite` only for documents `lopdf` cannot
//! import. Saves use a temporary sibling file followed by an atomic rename.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use lopdf::{Dictionary, Document as LopdfDocument, Object, ObjectId, Stream, StringFormat};
use subsetter::GlyphRemapper;
use ttf_parser::{Face, GlyphId};

use crate::error::{CoreError, Result};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
const PAGE_TREE_DEPTH_LIMIT: usize = 256;
const NOTO_SANS_REGULAR: &[u8] = include_bytes!("../assets/fonts/NotoSans-Regular.ttf");
const TEXT_MIN_SIZE: f32 = 4.0;
const TEXT_MAX_SIZE: f32 = 200.0;
const DEFAULT_TEXT_SIZE: f32 = 14.0;
const TEXT_FONT_RESOURCE_PREFIX: &str = "NotesText";
const TEXT_STAMPS_KEY: &[u8] = b"NotesTextStamps";
const MAX_MERGE_OBJECTS: usize = 500_000;
const MAX_MERGE_DEPTH: usize = 256;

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

fn finite(value: f32, fallback: f32) -> f32 {
    if value.is_finite() { value } else { fallback }
}

/// Validates a 1-based page number and returns its 0-based index.
pub fn validate_page(page: usize, page_count: usize) -> Result<usize> {
    if page == 0 || page > page_count {
        return Err(CoreError::InvalidPage(page));
    }
    Ok(page - 1)
}

/// Normalizes a rotation angle to 0, 90, 180, or 270 degrees.
pub fn normalize_rotation(degrees: i32) -> i32 {
    let quarters = ((degrees as f64 / 90.0).round() as i32).rem_euclid(4);
    quarters * 90
}

/// Maps a normalized displayed-page point (top-left origin) to PDF user-space
/// coordinates for a page with the given MediaBox and `/Rotate` value.
///
/// pdftoppm renders pages with `/Rotate` applied, so normalized coordinates are
/// relative to the rotated display area.
pub fn map_normalized_point(
    normalized: (f32, f32),
    media_box: (f32, f32, f32, f32),
    rotation: i32,
) -> (f32, f32) {
    let (x0, y0, x1, y1) = media_box;
    let width = x1 - x0;
    let height = y1 - y0;
    let u = finite(normalized.0, 0.0).clamp(0.0, 1.0);
    let v = finite(normalized.1, 0.0).clamp(0.0, 1.0);
    let (rx, ry) = match normalize_rotation(rotation) {
        90 => (v * width, u * height),
        180 => ((1.0 - u) * width, v * height),
        270 => ((1.0 - v) * width, (1.0 - u) * height),
        _ => (u * width, (1.0 - v) * height),
    };
    (x0 + rx, y0 + ry)
}

fn text_orientation(rotation: i32) -> (f32, f32, f32, f32) {
    match normalize_rotation(rotation) {
        90 => (0.0, 1.0, -1.0, 0.0),
        180 => (-1.0, 0.0, 0.0, -1.0),
        270 => (0.0, -1.0, 1.0, 0.0),
        _ => (1.0, 0.0, 0.0, 1.0),
    }
}

/// Computes the PDF text matrix `(a, b, c, d, e, f)` for a normalized
/// displayed-page anchor (left baseline, top-left origin) so text appears
/// upright and horizontal after the page `/Rotate` is applied.
pub fn text_matrix(
    pos_norm: (f32, f32),
    media_box: (f32, f32, f32, f32),
    rotation: i32,
) -> (f32, f32, f32, f32, f32, f32) {
    let (a, b, c, d) = text_orientation(rotation);
    let (e, f) = map_normalized_point(pos_norm, media_box, rotation);
    (a, b, c, d, e, f)
}

/// Maps a PDF user-space point back to normalized displayed-page coordinates
/// (0..1, top-left origin) for a page with the given MediaBox and `/Rotate`.
fn unmap_normalized_point(
    point: (f32, f32),
    media_box: (f32, f32, f32, f32),
    rotation: i32,
) -> (f32, f32) {
    let (x0, y0, x1, y1) = media_box;
    let width = (x1 - x0).max(f32::EPSILON);
    let height = (y1 - y0).max(f32::EPSILON);
    let rx = (point.0 - x0) / width;
    let ry = (point.1 - y0) / height;
    match normalize_rotation(rotation) {
        90 => (ry, rx),
        180 => (1.0 - rx, ry),
        270 => (1.0 - ry, 1.0 - rx),
        _ => (rx, 1.0 - ry),
    }
}

fn parse_color_object(object: &Object) -> Option<(f32, f32, f32)> {
    let array = object.as_array().ok()?;
    if array.len() < 3 {
        return None;
    }
    let mut color = [0.0f32; 3];
    for (slot, value) in color.iter_mut().zip(array.iter()) {
        *slot = value.as_float_f64().ok()? as f32;
    }
    Some((
        finite(color[0], 0.0).clamp(0.0, 1.0),
        finite(color[1], 0.0).clamp(0.0, 1.0),
        finite(color[2], 0.0).clamp(0.0, 1.0),
    ))
}

fn build_text_content(
    font_name: &str,
    size_pt: f32,
    color: (f32, f32, f32),
    matrix: (f32, f32, f32, f32, f32, f32),
    hex: &str,
) -> String {
    let (a, b, c, d, e, f) = matrix;
    format!(
        "q\n{r} {g} {b_col} rg\nBT\n/{font_name} {size} Tf\n{a} {b} {c} {d} {e} {f} Tm\n<{hex}> Tj\nET\nQ\n",
        r = format_pdf_number(color.0),
        g = format_pdf_number(color.1),
        b_col = format_pdf_number(color.2),
        size = format_pdf_number(size_pt),
        a = format_pdf_number(a),
        b = format_pdf_number(b),
        c = format_pdf_number(c),
        d = format_pdf_number(d),
        e = format_pdf_number(e),
        f = format_pdf_number(f),
    )
}

fn clamp_text_size(size_pt: f32) -> f32 {
    if size_pt.is_finite() {
        size_pt.clamp(TEXT_MIN_SIZE, TEXT_MAX_SIZE)
    } else {
        DEFAULT_TEXT_SIZE
    }
}

pub(crate) fn format_pdf_number(value: f32) -> String {
    let value = finite(value, 0.0);
    if value == 0.0 {
        return "0".to_string();
    }
    let text = format!("{value:.4}");
    let trimmed = text.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() || trimmed == "-0" {
        "0".to_string()
    } else {
        trimmed.to_string()
    }
}

pub(crate) fn font_post_script_name(face: &Face<'_>) -> String {
    let raw = face
        .names()
        .into_iter()
        .filter(|name| name.name_id == ttf_parser::name_id::POST_SCRIPT_NAME)
        .find_map(|name| name.to_string())
        .unwrap_or_else(|| "NotoSans-Regular".to_string());
    let cleaned: String = raw
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
        .collect();
    if cleaned.is_empty() {
        "NotoSans-Regular".to_string()
    } else {
        cleaned
    }
}

pub(crate) struct FontDescriptorMetrics {
    pub(crate) bbox: [i64; 4],
    pub(crate) ascent: i64,
    pub(crate) descent: i64,
    pub(crate) cap_height: i64,
    pub(crate) post_script_name: String,
}

pub(crate) fn font_descriptor_metrics(
    face: &Face<'_>,
    fallback: &Face<'_>,
) -> FontDescriptorMetrics {
    let chosen = if face.units_per_em() == 0 {
        fallback
    } else {
        face
    };
    let units_per_em = chosen.units_per_em().max(1);
    let scale = 1000.0 / f64::from(units_per_em);
    let scaled = |value: f64| -> i64 { (value * scale).round() as i64 };
    let bbox = chosen.global_bounding_box();
    let ascent = scaled(f64::from(chosen.ascender()));
    let descent = scaled(f64::from(chosen.descender()));
    let cap_height = chosen
        .tables()
        .os2
        .and_then(|os2| os2.capital_height())
        .map(|value| scaled(f64::from(value)))
        .filter(|value| *value > 0)
        .unwrap_or(ascent);
    FontDescriptorMetrics {
        bbox: [
            scaled(f64::from(bbox.x_min)),
            scaled(f64::from(bbox.y_min)),
            scaled(f64::from(bbox.x_max)),
            scaled(f64::from(bbox.y_max)),
        ],
        ascent,
        descent,
        cap_height,
        post_script_name: font_post_script_name(chosen),
    }
}

pub(crate) fn map_glyph(remapped: bool, remapper: &GlyphRemapper, old_gid: u16) -> u16 {
    if remapped {
        remapper.get(old_gid).unwrap_or(0)
    } else {
        old_gid
    }
}

fn map_text_glyphs(face: &Face<'_>, text: &str) -> Result<(Vec<u16>, BTreeMap<u16, char>)> {
    let fallback = face.glyph_index('?');
    let mut glyphs = Vec::new();
    let mut used_glyphs = BTreeMap::new();
    for ch in text.chars() {
        if ch == '\n' || ch == '\r' {
            continue;
        }
        let (glyph, mapped_char) = match face.glyph_index(ch) {
            Some(glyph) => (glyph, ch),
            None => match fallback {
                Some(glyph) => (glyph, '?'),
                None => (GlyphId(0), '?'),
            },
        };
        glyphs.push(glyph.0);
        used_glyphs.entry(glyph.0).or_insert(mapped_char);
    }
    if glyphs.is_empty() {
        return Err(parse_error("text contains no printable characters"));
    }
    Ok((glyphs, used_glyphs))
}

pub(crate) fn build_glyph_hex(glyphs: &[u16]) -> String {
    let mut out = String::with_capacity(glyphs.len() * 4);
    for glyph in glyphs {
        out.push_str(&format!("{glyph:04X}"));
    }
    out
}

pub(crate) fn build_width_array(widths: &[(u16, i64)]) -> Object {
    let mut items = Vec::new();
    let mut index = 0usize;
    while index < widths.len() {
        let start = widths[index].0;
        let mut run = Vec::new();
        let mut expected = start;
        while index < widths.len() && widths[index].0 == expected {
            run.push(Object::Integer(widths[index].1));
            index += 1;
            expected = expected.saturating_add(1);
        }
        items.push(Object::Integer(i64::from(start)));
        items.push(Object::Array(run));
    }
    Object::Array(items)
}

pub(crate) fn build_to_unicode_cmap(glyphs: &[(u16, char)]) -> String {
    let mut out = String::from(
        "/CIDInit /ProcSet findresource begin\n\
         12 dict begin\n\
         begincmap\n\
         /CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n\
         /CMapName /Adobe-Identity-UCS def\n\
         /CMapType 2 def\n\
         1 begincodespacerange\n\
         <0000> <FFFF>\n\
         endcodespacerange\n",
    );
    for chunk in glyphs.chunks(100) {
        out.push_str(&format!("{} beginbfchar\n", chunk.len()));
        for (glyph, ch) in chunk {
            let mut units = [0u16; 2];
            let encoded = ch.encode_utf16(&mut units);
            out.push_str(&format!("<{glyph:04X}> <"));
            for unit in encoded {
                out.push_str(&format!("{unit:04X}"));
            }
            out.push_str(">\n");
        }
        out.push_str("endbfchar\n");
    }
    out.push_str(
        "endcmap\n\
         CMapName currentdict /CMap defineresource pop\n\
         end\n\
         end\n",
    );
    out
}

fn unique_sibling_path(path: &Path, tag: &str) -> PathBuf {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| "document.pdf".to_string());
    let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    parent.join(format!(
        ".{name}.{tag}.{}.{}.tmp",
        std::process::id(),
        counter
    ))
}

pub(crate) fn pdf_utf16_string(text: &str) -> Object {
    let mut bytes = Vec::with_capacity(2 + text.len() * 2);
    bytes.extend_from_slice(&[0xFE, 0xFF]);
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_be_bytes());
    }
    Object::String(bytes, StringFormat::Hexadecimal)
}

fn color_array(color: (f32, f32, f32)) -> Object {
    Object::Array(vec![
        Object::Real(f64::from(finite(color.0, 0.0).clamp(0.0, 1.0))),
        Object::Real(f64::from(finite(color.1, 0.0).clamp(0.0, 1.0))),
        Object::Real(f64::from(finite(color.2, 0.0).clamp(0.0, 1.0))),
    ])
}

fn number_array(values: &[f32]) -> Object {
    Object::Array(
        values
            .iter()
            .map(|value| Object::Real(f64::from(finite(*value, 0.0))))
            .collect(),
    )
}

#[derive(Clone, Default)]
struct InheritedPageAttrs {
    media_box: Option<Object>,
    crop_box: Option<Object>,
    resources: Option<Object>,
    rotate: Option<Object>,
}

impl InheritedPageAttrs {
    fn updated(&self, dictionary: &Dictionary) -> Self {
        let mut next = self.clone();
        for (key, slot) in [
            (b"MediaBox".as_slice(), &mut next.media_box),
            (b"CropBox".as_slice(), &mut next.crop_box),
            (b"Resources".as_slice(), &mut next.resources),
            (b"Rotate".as_slice(), &mut next.rotate),
        ] {
            if let Ok(value) = dictionary.get(key) {
                *slot = Some(value.clone());
            }
        }
        next
    }

    fn apply_missing(&self, page: &mut Dictionary) {
        if !page.has(b"MediaBox")
            && let Some(value) = &self.media_box
        {
            page.set("MediaBox", value.clone());
        }
        if !page.has(b"CropBox")
            && let Some(value) = &self.crop_box
        {
            page.set("CropBox", value.clone());
        }
        if !page.has(b"Resources")
            && let Some(value) = &self.resources
        {
            page.set("Resources", value.clone());
        }
        if !page.has(b"Rotate")
            && let Some(value) = &self.rotate
        {
            page.set("Rotate", value.clone());
        }
    }
}

fn collect_page_tree(
    document: &LopdfDocument,
    node_id: ObjectId,
    inherited: &InheritedPageAttrs,
    pages: &mut Vec<(ObjectId, InheritedPageAttrs)>,
    visited: &mut HashSet<ObjectId>,
    depth: usize,
) -> Result<()> {
    if depth > PAGE_TREE_DEPTH_LIMIT {
        return Err(parse_error("page tree exceeds nesting limit"));
    }
    let dictionary = document.get_dictionary(node_id).map_err(lopdf_error)?;
    let node_type = dictionary.get_type().map_err(lopdf_error)?;
    if node_type == b"Page" {
        pages.push((node_id, inherited.clone()));
        return Ok(());
    }
    if node_type != b"Pages" && !dictionary.has(b"Kids") {
        return Err(parse_error("unexpected page tree node"));
    }
    let next_inherited = inherited.updated(dictionary);
    let kids = dictionary
        .get_deref(b"Kids", document)
        .map_err(lopdf_error)?
        .as_array()
        .map_err(lopdf_error)?;
    for kid in kids {
        let kid_id = kid.as_reference().map_err(lopdf_error)?;
        if !visited.insert(kid_id) {
            continue;
        }
        collect_page_tree(document, kid_id, &next_inherited, pages, visited, depth + 1)?;
    }
    Ok(())
}

fn update_root_kids(
    document: &mut LopdfDocument,
    root_id: ObjectId,
    page_ids: &[ObjectId],
) -> Result<()> {
    let root = document.get_dictionary_mut(root_id).map_err(lopdf_error)?;
    root.set("Type", Object::Name(b"Pages".to_vec()));
    root.set(
        "Kids",
        Object::Array(page_ids.iter().map(|id| Object::Reference(*id)).collect()),
    );
    root.set("Count", Object::Integer(page_ids.len() as i64));
    Ok(())
}

/// Flattens a possibly nested page tree into a root Pages node with direct
/// page kids, materializing inherited page attributes first.
fn flatten_page_tree(document: &mut LopdfDocument) -> Result<(ObjectId, Vec<ObjectId>)> {
    let root_id = document
        .catalog()
        .map_err(lopdf_error)?
        .get(b"Pages")
        .map_err(lopdf_error)?
        .as_reference()
        .map_err(lopdf_error)?;
    let mut pages = Vec::new();
    let mut visited = HashSet::new();
    visited.insert(root_id);
    collect_page_tree(
        document,
        root_id,
        &InheritedPageAttrs::default(),
        &mut pages,
        &mut visited,
        0,
    )?;
    if pages.is_empty() {
        return Err(parse_error("PDF has no pages"));
    }
    for (page_id, inherited) in &pages {
        let page = document.get_dictionary_mut(*page_id).map_err(lopdf_error)?;
        inherited.apply_missing(page);
        page.set("Parent", Object::Reference(root_id));
    }
    let page_ids: Vec<ObjectId> = pages.iter().map(|(page_id, _)| *page_id).collect();
    update_root_kids(document, root_id, &page_ids)?;
    Ok((root_id, page_ids))
}

struct MergeCopyContext {
    page_map: HashMap<ObjectId, ObjectId>,
    remap: HashMap<ObjectId, ObjectId>,
    skip_ids: HashSet<ObjectId>,
    budget: usize,
}

fn merge_remap_object(
    merged: &mut LopdfDocument,
    source: &LopdfDocument,
    object: &Object,
    context: &mut MergeCopyContext,
    depth: usize,
) -> Result<Object> {
    if depth > MAX_MERGE_DEPTH {
        return Err(parse_error("PDF merge nesting exceeds limit"));
    }
    match object {
        Object::Reference(old_id) => {
            merge_remap_reference(merged, source, *old_id, context, depth + 1)
        }
        Object::Array(array) => {
            let mut copied = Vec::with_capacity(array.len());
            for item in array {
                copied.push(merge_remap_object(
                    merged,
                    source,
                    item,
                    context,
                    depth + 1,
                )?);
            }
            Ok(Object::Array(copied))
        }
        Object::Dictionary(dictionary) => Ok(Object::Dictionary(merge_remap_dictionary(
            merged,
            source,
            dictionary,
            context,
            depth + 1,
        )?)),
        Object::Stream(stream) => {
            let mut copied = stream.clone();
            copied.dict = merge_remap_dictionary(merged, source, &stream.dict, context, depth + 1)?;
            copied.start_position = None;
            copied
                .dict
                .set("Length", Object::Integer(copied.content.len() as i64));
            Ok(Object::Stream(copied))
        }
        other => Ok(other.clone()),
    }
}

fn merge_remap_reference(
    merged: &mut LopdfDocument,
    source: &LopdfDocument,
    old_id: ObjectId,
    context: &mut MergeCopyContext,
    depth: usize,
) -> Result<Object> {
    if let Some(new_page_id) = context.page_map.get(&old_id) {
        return Ok(Object::Reference(*new_page_id));
    }
    if context.skip_ids.contains(&old_id) {
        return Ok(Object::Null);
    }
    if let Some(new_id) = context.remap.get(&old_id) {
        return Ok(Object::Reference(*new_id));
    }
    if context.budget == 0 {
        return Err(parse_error("PDF merge exceeds object limit"));
    }
    context.budget -= 1;
    let new_id = merged.try_new_object_id().map_err(lopdf_error)?;
    context.remap.insert(old_id, new_id);
    let Some(source_object) = source.objects.get(&old_id) else {
        return Err(parse_error(format!(
            "source PDF is missing referenced object {old_id:?}"
        )));
    };
    let copied = merge_remap_object(merged, source, source_object, context, depth + 1)?;
    merged.objects.insert(new_id, copied);
    Ok(Object::Reference(new_id))
}

fn merge_remap_dictionary(
    merged: &mut LopdfDocument,
    source: &LopdfDocument,
    dictionary: &Dictionary,
    context: &mut MergeCopyContext,
    depth: usize,
) -> Result<Dictionary> {
    let mut copied = Dictionary::new();
    for (key, value) in dictionary.iter() {
        if let Object::Reference(old_id) = value
            && context.skip_ids.contains(old_id)
            && !context.page_map.contains_key(old_id)
        {
            continue;
        }
        let mapped = merge_remap_object(merged, source, value, context, depth + 1)?;
        copied.set(key.clone(), mapped);
    }
    Ok(copied)
}

fn merge_pages_in_process(
    merged: &mut LopdfDocument,
    source: &LopdfDocument,
    source_pages: &[ObjectId],
    source_root: ObjectId,
    source_catalog: Option<ObjectId>,
) -> Result<()> {
    let (root_id, mut page_ids) = flatten_page_tree(merged)?;
    let mut skip_ids = HashSet::new();
    skip_ids.insert(source_root);
    if let Some(catalog) = source_catalog {
        skip_ids.insert(catalog);
    }
    let mut page_map = HashMap::new();
    let mut new_page_ids = Vec::with_capacity(source_pages.len());
    for old_id in source_pages {
        let new_id = merged.try_new_object_id().map_err(lopdf_error)?;
        page_map.insert(*old_id, new_id);
        new_page_ids.push(new_id);
    }
    let mut context = MergeCopyContext {
        page_map,
        remap: HashMap::new(),
        skip_ids,
        budget: MAX_MERGE_OBJECTS,
    };
    for (old_id, new_id) in source_pages.iter().zip(new_page_ids.iter()) {
        let source_page = source.get_dictionary(*old_id).map_err(lopdf_error)?;
        let mut page = merge_remap_dictionary(merged, source, source_page, &mut context, 0)?;
        page.set("Parent", Object::Reference(root_id));
        merged.objects.insert(*new_id, Object::Dictionary(page));
        page_ids.push(*new_id);
    }
    update_root_kids(merged, root_id, &page_ids)
}

fn save_document_atomic(document: &mut LopdfDocument, path: &Path) -> Result<()> {
    let temp = unique_sibling_path(path, "save");
    if let Err(error) = document.save(&temp) {
        let _ = fs::remove_file(&temp);
        return Err(CoreError::Io(error));
    }
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(CoreError::Io(error));
    }
    Ok(())
}

/// A rectangle annotation kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RectKind {
    Box,
    Highlight,
}

/// A text stamp recorded in page metadata, with displayed normalized geometry.
#[derive(Debug, Clone, PartialEq)]
pub struct PdfTextStamp {
    pub id: u32,
    pub text: String,
    /// Displayed normalized baseline anchor (0..1, top-left origin).
    pub pos_norm: (f32, f32),
    /// Displayed normalized bounding box `(x0, y0, x1, y1)`.
    pub rect_norm: (f32, f32, f32, f32),
    pub size_pt: f32,
    pub color: (f32, f32, f32),
}

/// Editable PDF session backed by `lopdf`.
pub struct PdfEditSession {
    path: PathBuf,
    doc: LopdfDocument,
}

impl PdfEditSession {
    /// Opens a PDF for editing. Encrypted PDFs are rejected gracefully.
    pub fn open(path: &Path) -> Result<Self> {
        let doc = match LopdfDocument::load(path) {
            Ok(doc) => doc,
            Err(lopdf::Error::IO(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Err(CoreError::NotFound(path.display().to_string()));
            }
            Err(error) => return Err(lopdf_error(error)),
        };
        if doc.is_encrypted() || doc.trailer.has(b"Encrypt") {
            return Err(parse_error("encrypted PDFs are not supported for editing"));
        }
        if doc.get_pages().is_empty() {
            return Err(parse_error("PDF has no pages"));
        }
        Ok(Self {
            path: path.to_path_buf(),
            doc,
        })
    }

    pub fn page_count(&self) -> usize {
        self.doc.get_pages().len()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn page_id(&self, page: usize) -> Result<ObjectId> {
        let index = validate_page(page, self.page_count())?;
        self.doc
            .get_pages()
            .get(&(index as u32 + 1))
            .copied()
            .ok_or(CoreError::InvalidPage(page))
    }

    fn resolve_inherited_object(&self, page_id: ObjectId, key: &[u8]) -> Result<Option<Object>> {
        let mut current = Some(page_id);
        let mut depth = 0usize;
        while let Some(id) = current {
            if depth > PAGE_TREE_DEPTH_LIMIT {
                return Err(parse_error("page tree parent chain exceeds limit"));
            }
            let dictionary = self.doc.get_dictionary(id).map_err(lopdf_error)?;
            if let Ok(value) = dictionary.get(key) {
                return Ok(Some(value.clone()));
            }
            current = dictionary
                .get(b"Parent")
                .ok()
                .and_then(|parent| parent.as_reference().ok());
            depth += 1;
        }
        Ok(None)
    }

    fn resolve_media_box(&self, page_id: ObjectId) -> Result<(f32, f32, f32, f32)> {
        let object = self
            .resolve_inherited_object(page_id, b"MediaBox")?
            .ok_or_else(|| parse_error("page has no MediaBox"))?;
        let (_, resolved) = self.doc.dereference(&object).map_err(lopdf_error)?;
        let array = resolved.as_array().map_err(lopdf_error)?;
        if array.len() < 4 {
            return Err(parse_error("page MediaBox must have four numbers"));
        }
        let mut values = [0.0f32; 4];
        for (index, slot) in values.iter_mut().enumerate() {
            let (_, value) = self.doc.dereference(&array[index]).map_err(lopdf_error)?;
            *slot = value.as_float_f64().map_err(lopdf_error)? as f32;
        }
        if values[2] <= values[0] || values[3] <= values[1] {
            return Err(parse_error("page MediaBox has invalid dimensions"));
        }
        Ok((values[0], values[1], values[2], values[3]))
    }

    fn page_rotation(&self, page_id: ObjectId) -> Result<i32> {
        let Some(object) = self.resolve_inherited_object(page_id, b"Rotate")? else {
            return Ok(0);
        };
        let (_, resolved) = self.doc.dereference(&object).map_err(lopdf_error)?;
        let value = match resolved {
            Object::Integer(value) => *value as i32,
            Object::Real(value) => *value as i32,
            _ => 0,
        };
        Ok(normalize_rotation(value))
    }

    /// Returns the resolved MediaBox width and height in PDF points.
    pub fn page_size(&self, page: usize) -> Result<(f32, f32)> {
        let page_id = self.page_id(page)?;
        let (x0, y0, x1, y1) = self.resolve_media_box(page_id)?;
        Ok((x1 - x0, y1 - y0))
    }

    pub fn delete_page(&mut self, page: usize) -> Result<()> {
        let count = self.page_count();
        let index = validate_page(page, count)?;
        if count <= 1 {
            return Err(parse_error("cannot delete the last remaining page"));
        }
        let (root_id, mut page_ids) = flatten_page_tree(&mut self.doc)?;
        if index >= page_ids.len() {
            return Err(CoreError::InvalidPage(page));
        }
        let removed = page_ids.remove(index);
        update_root_kids(&mut self.doc, root_id, &page_ids)?;
        self.doc.objects.remove(&removed);
        self.doc.prune_objects();
        Ok(())
    }

    pub fn rotate_page(&mut self, page: usize, delta_degrees: i32) -> Result<()> {
        let page_id = self.page_id(page)?;
        let current = self.page_rotation(page_id)?;
        let next = normalize_rotation(current + delta_degrees);
        let dictionary = self.doc.get_dictionary_mut(page_id).map_err(lopdf_error)?;
        dictionary.set("Rotate", Object::Integer(i64::from(next)));
        Ok(())
    }

    pub fn move_page(&mut self, from: usize, to: usize) -> Result<()> {
        let count = self.page_count();
        let from_index = validate_page(from, count)?;
        let to_index = validate_page(to, count)?;
        if from_index == to_index {
            return Ok(());
        }
        let (root_id, mut page_ids) = flatten_page_tree(&mut self.doc)?;
        if from_index >= page_ids.len() || to_index >= page_ids.len() {
            return Err(CoreError::InvalidPage(if from_index >= page_ids.len() {
                from
            } else {
                to
            }));
        }
        let page_id = page_ids.remove(from_index);
        page_ids.insert(to_index, page_id);
        update_root_kids(&mut self.doc, root_id, &page_ids)
    }

    pub fn insert_blank_page(&mut self, after_page: usize) -> Result<()> {
        let count = self.page_count();
        let after_index = validate_page(after_page, count)?;
        let (root_id, mut page_ids) = flatten_page_tree(&mut self.doc)?;
        let Some(&neighbor_id) = page_ids.get(after_index) else {
            return Err(CoreError::InvalidPage(after_page));
        };
        let (x0, y0, x1, y1) = self.resolve_media_box(neighbor_id)?;
        let resources = self
            .doc
            .get_dictionary(neighbor_id)
            .ok()
            .and_then(|dictionary| dictionary.get(b"Resources").ok().cloned())
            .unwrap_or_else(|| Object::Dictionary(Dictionary::new()));
        let empty_content = self
            .doc
            .try_add_object(Object::Stream(Stream::new(Dictionary::new(), Vec::new())))
            .map_err(lopdf_error)?;
        let mut page = Dictionary::new();
        page.set("Type", Object::Name(b"Page".to_vec()));
        page.set("Parent", Object::Reference(root_id));
        page.set(
            "MediaBox",
            Object::Array(vec![
                Object::Real(f64::from(x0)),
                Object::Real(f64::from(y0)),
                Object::Real(f64::from(x1)),
                Object::Real(f64::from(y1)),
            ]),
        );
        page.set("Resources", resources);
        page.set("Contents", Object::Reference(empty_content));
        let new_page_id = self
            .doc
            .try_add_object(Object::Dictionary(page))
            .map_err(lopdf_error)?;
        page_ids.insert(after_index + 1, new_page_id);
        update_root_kids(&mut self.doc, root_id, &page_ids)
    }

    fn append_annotation(&mut self, page_id: ObjectId, annotation_id: ObjectId) -> Result<()> {
        let annots_ref = match self
            .doc
            .get_dictionary(page_id)
            .map_err(lopdf_error)?
            .get(b"Annots")
        {
            Ok(Object::Reference(id)) => Some(*id),
            _ => None,
        };
        if let Some(array_id) = annots_ref
            && matches!(self.doc.objects.get(&array_id), Some(Object::Array(_)))
            && let Some(Object::Array(array)) = self.doc.objects.get_mut(&array_id)
        {
            array.push(Object::Reference(annotation_id));
            return Ok(());
        }
        let page = self.doc.get_dictionary_mut(page_id).map_err(lopdf_error)?;
        match page.get_mut(b"Annots") {
            Ok(Object::Array(array)) => array.push(Object::Reference(annotation_id)),
            Ok(other) => {
                let existing = std::mem::replace(other, Object::Null);
                let mut entries = Vec::new();
                if !existing.is_null() {
                    entries.push(existing);
                }
                entries.push(Object::Reference(annotation_id));
                page.set("Annots", Object::Array(entries));
            }
            Err(_) => {
                page.set(
                    "Annots",
                    Object::Array(vec![Object::Reference(annotation_id)]),
                );
            }
        }
        Ok(())
    }

    fn add_annotation(&mut self, page_id: ObjectId, annotation: Dictionary) -> Result<()> {
        let annotation_id = self
            .doc
            .try_add_object(Object::Dictionary(annotation))
            .map_err(lopdf_error)?;
        self.append_annotation(page_id, annotation_id)
    }

    fn map_rect(
        &self,
        page_id: ObjectId,
        rect: (f32, f32, f32, f32),
    ) -> Result<(f32, f32, f32, f32)> {
        let media_box = self.resolve_media_box(page_id)?;
        let rotation = self.page_rotation(page_id)?;
        let x0 = finite(rect.0, 0.0).min(finite(rect.2, 0.0)).clamp(0.0, 1.0);
        let y0 = finite(rect.1, 0.0).min(finite(rect.3, 0.0)).clamp(0.0, 1.0);
        let x1 = finite(rect.0, 0.0).max(finite(rect.2, 0.0)).clamp(0.0, 1.0);
        let y1 = finite(rect.1, 0.0).max(finite(rect.3, 0.0)).clamp(0.0, 1.0);
        let (ax, ay) = map_normalized_point((x0, y0), media_box, rotation);
        let (bx, by) = map_normalized_point((x1, y1), media_box, rotation);
        Ok((ax.min(bx), ay.min(by), ax.max(bx), ay.max(by)))
    }

    /// Adds a rectangle Box (`/Square`) or Highlight annotation.
    pub fn add_rect(
        &mut self,
        page: usize,
        rect_norm: (f32, f32, f32, f32),
        kind: RectKind,
        color: (f32, f32, f32),
    ) -> Result<()> {
        let page_id = self.page_id(page)?;
        let (x0, y0, x1, y1) = self.map_rect(page_id, rect_norm)?;
        let mut annotation = Dictionary::new();
        annotation.set("Type", Object::Name(b"Annot".to_vec()));
        annotation.set(
            "Subtype",
            Object::Name(match kind {
                RectKind::Box => b"Square".to_vec(),
                RectKind::Highlight => b"Highlight".to_vec(),
            }),
        );
        annotation.set("Rect", number_array(&[x0, y0, x1, y1]));
        annotation.set("C", color_array(color));
        annotation.set("F", Object::Integer(4));
        match kind {
            RectKind::Box => {
                annotation.set(
                    "Border",
                    Object::Array(vec![
                        Object::Integer(0),
                        Object::Integer(0),
                        Object::Integer(1),
                    ]),
                );
            }
            RectKind::Highlight => {
                annotation.set(
                    "QuadPoints",
                    number_array(&[x0, y1, x1, y1, x0, y0, x1, y0]),
                );
            }
        }
        self.add_annotation(page_id, annotation)
    }

    /// Adds a freehand Ink annotation with one or more normalized strokes.
    pub fn add_ink(
        &mut self,
        page: usize,
        strokes: &[Vec<(f32, f32)>],
        color: (f32, f32, f32),
        width: f32,
    ) -> Result<()> {
        let page_id = self.page_id(page)?;
        let media_box = self.resolve_media_box(page_id)?;
        let rotation = self.page_rotation(page_id)?;
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        let mut ink_list = Vec::new();
        for stroke in strokes {
            if stroke.is_empty() {
                continue;
            }
            let mut numbers = Vec::with_capacity(stroke.len() * 2);
            for &point in stroke {
                let (x, y) = map_normalized_point(point, media_box, rotation);
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
                numbers.push(Object::Real(f64::from(x)));
                numbers.push(Object::Real(f64::from(y)));
            }
            ink_list.push(Object::Array(numbers));
        }
        if ink_list.is_empty() {
            return Err(parse_error("ink annotation requires at least one point"));
        }
        let width = if width.is_finite() && width > 0.0 {
            width
        } else {
            1.0
        };
        let padding = width * 0.5 + 1.0;
        let mut border_style = Dictionary::new();
        border_style.set("W", Object::Real(f64::from(width)));
        let mut annotation = Dictionary::new();
        annotation.set("Type", Object::Name(b"Annot".to_vec()));
        annotation.set("Subtype", Object::Name(b"Ink".to_vec()));
        annotation.set(
            "Rect",
            number_array(&[
                min_x - padding,
                min_y - padding,
                max_x + padding,
                max_y + padding,
            ]),
        );
        annotation.set("InkList", Object::Array(ink_list));
        annotation.set("BS", Object::Dictionary(border_style));
        annotation.set("C", color_array(color));
        annotation.set("F", Object::Integer(4));
        self.add_annotation(page_id, annotation)
    }

    /// Adds a sticky-note Text annotation. Contents are encoded as UTF-16BE
    /// with a BOM so Turkish and other Unicode text round-trips safely.
    pub fn add_note(
        &mut self,
        page: usize,
        pos_norm: (f32, f32),
        text: &str,
        color: (f32, f32, f32),
    ) -> Result<()> {
        let page_id = self.page_id(page)?;
        let media_box = self.resolve_media_box(page_id)?;
        let rotation = self.page_rotation(page_id)?;
        let (x, y) = map_normalized_point(pos_norm, media_box, rotation);
        let half = 12.0;
        let mut annotation = Dictionary::new();
        annotation.set("Type", Object::Name(b"Annot".to_vec()));
        annotation.set("Subtype", Object::Name(b"Text".to_vec()));
        annotation.set(
            "Rect",
            number_array(&[x - half, y - half, x + half, y + half]),
        );
        annotation.set("Contents", pdf_utf16_string(text));
        annotation.set("Name", Object::Name(b"Comment".to_vec()));
        annotation.set("C", color_array(color));
        annotation.set("F", Object::Integer(4));
        self.add_annotation(page_id, annotation)
    }

    fn append_page_content(&mut self, page_id: ObjectId, content: Vec<u8>) -> Result<ObjectId> {
        let content_id = self
            .doc
            .try_add_object(Object::Stream(Stream::new(Dictionary::new(), content)))
            .map_err(lopdf_error)?;
        let indirect_array = match self
            .doc
            .get_dictionary(page_id)
            .map_err(lopdf_error)?
            .get(b"Contents")
        {
            Ok(Object::Reference(id)) => {
                matches!(self.doc.objects.get(id), Some(Object::Array(_))).then_some(*id)
            }
            _ => None,
        };
        if let Some(array_id) = indirect_array
            && let Some(Object::Array(array)) = self.doc.objects.get_mut(&array_id)
        {
            array.push(Object::Reference(content_id));
            return Ok(content_id);
        }
        let page = self.doc.get_dictionary_mut(page_id).map_err(lopdf_error)?;
        match page.get_mut(b"Contents") {
            Ok(Object::Array(array)) => array.push(Object::Reference(content_id)),
            Ok(other) => {
                let existing = std::mem::replace(other, Object::Null);
                let mut entries = Vec::new();
                if !existing.is_null() {
                    entries.push(existing);
                }
                entries.push(Object::Reference(content_id));
                page.set("Contents", Object::Array(entries));
            }
            Err(_) => {
                page.set(
                    "Contents",
                    Object::Array(vec![Object::Reference(content_id)]),
                );
            }
        }
        Ok(content_id)
    }

    fn attach_font_resource(&mut self, page_id: ObjectId, font_id: ObjectId) -> Result<String> {
        let resources_object = self.resolve_inherited_object(page_id, b"Resources")?;
        let mut resources = match resources_object {
            Some(object) => {
                let (_, resolved) = self.doc.dereference(&object).map_err(lopdf_error)?;
                resolved.as_dict().map_err(lopdf_error)?.clone()
            }
            None => Dictionary::new(),
        };
        let mut fonts = match resources.get(b"Font").ok().cloned() {
            Some(object) => {
                let (_, resolved) = self.doc.dereference(&object).map_err(lopdf_error)?;
                resolved.as_dict().cloned().unwrap_or_default()
            }
            None => Dictionary::new(),
        };
        let mut index = 0usize;
        let font_name = loop {
            let candidate = format!("{TEXT_FONT_RESOURCE_PREFIX}{index}");
            if fonts.get(candidate.as_bytes()).is_err() {
                break candidate;
            }
            index += 1;
            if index > 100_000 {
                return Err(parse_error("too many text font resources on page"));
            }
        };
        fonts.set(font_name.as_str(), Object::Reference(font_id));
        resources.set("Font", Object::Dictionary(fonts));
        let page = self.doc.get_dictionary_mut(page_id).map_err(lopdf_error)?;
        page.set("Resources", Object::Dictionary(resources));
        Ok(font_name)
    }

    fn page_stamp_array(&self, page_id: ObjectId) -> Result<Vec<Object>> {
        let page = self.doc.get_dictionary(page_id).map_err(lopdf_error)?;
        let Ok(object) = page.get(TEXT_STAMPS_KEY) else {
            return Ok(Vec::new());
        };
        let resolved = match object {
            Object::Reference(id) => match self.doc.objects.get(id) {
                Some(value) => value,
                None => return Ok(Vec::new()),
            },
            other => other,
        };
        match resolved {
            Object::Array(array) => Ok(array.clone()),
            _ => Ok(Vec::new()),
        }
    }

    fn set_page_stamp_array(&mut self, page_id: ObjectId, stamps: Vec<Object>) -> Result<()> {
        let page = self.doc.get_dictionary_mut(page_id).map_err(lopdf_error)?;
        if stamps.is_empty() {
            page.remove(TEXT_STAMPS_KEY);
        } else {
            page.set(TEXT_STAMPS_KEY, Object::Array(stamps));
        }
        Ok(())
    }

    fn resolve_stamp_dictionary<'a>(&'a self, object: &'a Object) -> Option<&'a Dictionary> {
        match object {
            Object::Dictionary(dict) => Some(dict),
            Object::Reference(id) => self
                .doc
                .objects
                .get(id)
                .and_then(|value| value.as_dict().ok()),
            _ => None,
        }
    }

    fn stamp_id(dict: &Dictionary) -> Option<u32> {
        let value = dict.get(b"Id").ok()?.as_i64().ok()?;
        u32::try_from(value).ok()
    }

    fn next_text_stamp_id(&self) -> Result<u32> {
        let mut max_id = 0u32;
        for page_id in self.doc.get_pages().values() {
            for object in self.page_stamp_array(*page_id)? {
                if let Some(dict) = self.resolve_stamp_dictionary(&object)
                    && let Some(id) = Self::stamp_id(dict)
                {
                    max_id = max_id.max(id);
                }
            }
        }
        max_id
            .checked_add(1)
            .ok_or_else(|| parse_error("text stamp id overflow"))
    }

    fn empty_content_stream_id(&mut self) -> Result<ObjectId> {
        self.doc
            .try_add_object(Object::Stream(Stream::new(Dictionary::new(), Vec::new())))
            .map_err(lopdf_error)
    }

    fn remove_page_content_stream(&mut self, page_id: ObjectId, stream_id: ObjectId) -> Result<()> {
        let contents = self
            .doc
            .get_dictionary(page_id)
            .map_err(lopdf_error)?
            .get(b"Contents")
            .ok()
            .cloned();
        let Some(contents) = contents else {
            return Ok(());
        };
        match contents {
            Object::Reference(id) => {
                let is_array = matches!(self.doc.objects.get(&id), Some(Object::Array(_)));
                if is_array {
                    let mut emptied = false;
                    if let Some(Object::Array(array)) = self.doc.objects.get_mut(&id) {
                        array.retain(|object| object.as_reference().ok() != Some(stream_id));
                        emptied = array.is_empty();
                    }
                    if emptied {
                        let empty_id = self.empty_content_stream_id()?;
                        let page = self.doc.get_dictionary_mut(page_id).map_err(lopdf_error)?;
                        page.set("Contents", Object::Reference(empty_id));
                    }
                } else if id == stream_id {
                    let empty_id = self.empty_content_stream_id()?;
                    let page = self.doc.get_dictionary_mut(page_id).map_err(lopdf_error)?;
                    page.set("Contents", Object::Reference(empty_id));
                }
            }
            Object::Array(mut array) => {
                array.retain(|object| object.as_reference().ok() != Some(stream_id));
                if array.is_empty() {
                    let empty_id = self.empty_content_stream_id()?;
                    let page = self.doc.get_dictionary_mut(page_id).map_err(lopdf_error)?;
                    page.set("Contents", Object::Reference(empty_id));
                } else {
                    let page = self.doc.get_dictionary_mut(page_id).map_err(lopdf_error)?;
                    page.set("Contents", Object::Array(array));
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn parse_text_stamp(
        &self,
        object: &Object,
        media_box: (f32, f32, f32, f32),
        current_rotation: i32,
    ) -> Option<PdfTextStamp> {
        let dict = self.resolve_stamp_dictionary(object)?;
        let id = Self::stamp_id(dict)?;
        let text = lopdf::decode_text_string(dict.get(b"Text").ok()?).ok()?;
        let x = dict.get(b"X").ok()?.as_float_f64().ok()? as f32;
        let y = dict.get(b"Y").ok()?.as_float_f64().ok()? as f32;
        let size_pt = dict.get(b"Size").ok()?.as_float_f64().ok()? as f32;
        let width = dict.get(b"Width").ok()?.as_float_f64().ok()? as f32;
        let height = dict
            .get(b"Height")
            .ok()
            .and_then(|value| value.as_float_f64().ok())
            .map(|value| value as f32)
            .unwrap_or(size_pt * 1.2);
        if !x.is_finite()
            || !y.is_finite()
            || !size_pt.is_finite()
            || !width.is_finite()
            || !height.is_finite()
        {
            return None;
        }
        let color = dict
            .get(b"Color")
            .ok()
            .and_then(parse_color_object)
            .unwrap_or((0.0, 0.0, 0.0));
        let creation_rotation = dict
            .get(b"Rotate")
            .ok()
            .and_then(|value| value.as_i64().ok())
            .map(|value| normalize_rotation(value as i32))
            .unwrap_or(0);
        let (a, b, c, d) = text_orientation(creation_rotation);
        let p0 = (x, y);
        let p1 = (x + a * width, y + b * width);
        let up = (c * height, d * height);
        let p2 = (p1.0 + up.0, p1.1 + up.1);
        let p3 = (p0.0 + up.0, p0.1 + up.1);
        let n0 = unmap_normalized_point(p0, media_box, current_rotation);
        let n1 = unmap_normalized_point(p1, media_box, current_rotation);
        let n2 = unmap_normalized_point(p2, media_box, current_rotation);
        let n3 = unmap_normalized_point(p3, media_box, current_rotation);
        let min_x = n0.0.min(n1.0).min(n2.0).min(n3.0);
        let min_y = n0.1.min(n1.1).min(n2.1).min(n3.1);
        let max_x = n0.0.max(n1.0).max(n2.0).max(n3.0);
        let max_y = n0.1.max(n1.1).max(n2.1).max(n3.1);
        Some(PdfTextStamp {
            id,
            text,
            pos_norm: unmap_normalized_point((x, y), media_box, current_rotation),
            rect_norm: (min_x, min_y, max_x, max_y),
            size_pt,
            color,
        })
    }

    /// Lists text stamps recorded on the page, with displayed normalized
    /// coordinates. Malformed metadata entries are ignored.
    pub fn list_text_stamps(&self, page: usize) -> Result<Vec<PdfTextStamp>> {
        let page_id = self.page_id(page)?;
        let media_box = self.resolve_media_box(page_id)?;
        let current_rotation = self.page_rotation(page_id)?;
        let stamps = self.page_stamp_array(page_id)?;
        Ok(stamps
            .iter()
            .filter_map(|object| self.parse_text_stamp(object, media_box, current_rotation))
            .collect())
    }

    /// Moves a text stamp to a new displayed normalized anchor, rewriting its
    /// content stream and metadata (counter-rotating for the current page
    /// rotation).
    pub fn move_text_stamp(
        &mut self,
        page: usize,
        id: u32,
        new_pos_norm: (f32, f32),
    ) -> Result<()> {
        let page_id = self.page_id(page)?;
        let mut stamps = self.page_stamp_array(page_id)?;
        let index = stamps
            .iter()
            .position(|object| {
                self.resolve_stamp_dictionary(object)
                    .and_then(Self::stamp_id)
                    == Some(id)
            })
            .ok_or_else(|| parse_error(format!("text stamp {id} not found on page {page}")))?;
        let mut dict = self
            .resolve_stamp_dictionary(&stamps[index])
            .ok_or_else(|| parse_error("malformed text stamp metadata"))?
            .clone();
        let stream_id = dict
            .get(b"Stream")
            .ok()
            .and_then(|object| object.as_reference().ok())
            .ok_or_else(|| parse_error("text stamp has no content stream reference"))?;
        let font_name = lopdf::decode_text_string(dict.get(b"Font").map_err(lopdf_error)?)
            .map_err(|_| parse_error("text stamp has invalid font resource name"))?;
        let hex = dict
            .get(b"Encoded")
            .map_err(lopdf_error)?
            .as_str()
            .map_err(lopdf_error)?
            .to_vec();
        let hex = String::from_utf8(hex)
            .map_err(|_| parse_error("text stamp has invalid encoded glyphs"))?;
        let size_pt = dict
            .get(b"Size")
            .map_err(lopdf_error)?
            .as_float_f64()
            .map_err(lopdf_error)? as f32;
        let color = dict
            .get(b"Color")
            .ok()
            .and_then(parse_color_object)
            .unwrap_or((0.0, 0.0, 0.0));
        let media_box = self.resolve_media_box(page_id)?;
        let rotation = self.page_rotation(page_id)?;
        let matrix = text_matrix(new_pos_norm, media_box, rotation);
        let content = build_text_content(&font_name, size_pt, color, matrix, &hex);
        let stream_object = self
            .doc
            .objects
            .get_mut(&stream_id)
            .ok_or_else(|| parse_error("text stamp content stream is missing"))?;
        match stream_object {
            Object::Stream(stream) => stream.set_content(content.into_bytes()),
            _ => return Err(parse_error("text stamp content stream is not a stream")),
        }
        dict.set("X", Object::Real(f64::from(matrix.4)));
        dict.set("Y", Object::Real(f64::from(matrix.5)));
        dict.set("Rotate", Object::Integer(i64::from(rotation)));
        stamps[index] = Object::Dictionary(dict);
        self.set_page_stamp_array(page_id, stamps)
    }

    /// Deletes a text stamp: removes its content stream reference from the
    /// page and its metadata entry. Font objects are left unused.
    pub fn delete_text_stamp(&mut self, page: usize, id: u32) -> Result<()> {
        let page_id = self.page_id(page)?;
        let mut stamps = self.page_stamp_array(page_id)?;
        let index = stamps
            .iter()
            .position(|object| {
                self.resolve_stamp_dictionary(object)
                    .and_then(Self::stamp_id)
                    == Some(id)
            })
            .ok_or_else(|| parse_error(format!("text stamp {id} not found on page {page}")))?;
        let stream_id = self
            .resolve_stamp_dictionary(&stamps[index])
            .and_then(|dict| dict.get(b"Stream").ok())
            .and_then(|object| object.as_reference().ok());
        stamps.remove(index);
        self.set_page_stamp_array(page_id, stamps)?;
        if let Some(stream_id) = stream_id {
            self.remove_page_content_stream(page_id, stream_id)?;
        }
        Ok(())
    }

    fn build_text_font_descriptor(
        &mut self,
        metrics: &FontDescriptorMetrics,
        font_data: &[u8],
    ) -> Result<ObjectId> {
        let mut font_stream_dict = Dictionary::new();
        font_stream_dict.set("Length1", Object::Integer(font_data.len() as i64));
        let font_stream = Stream::new(font_stream_dict, font_data.to_vec()).with_compression(false);
        let font_file_id = self
            .doc
            .try_add_object(Object::Stream(font_stream))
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
        self.doc
            .try_add_object(Object::Dictionary(descriptor))
            .map_err(lopdf_error)
    }

    fn build_cid_font(
        &mut self,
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
        self.doc
            .try_add_object(Object::Dictionary(cid))
            .map_err(lopdf_error)
    }

    /// Adds visible, selectable text to the page content using a subset of
    /// the embedded Noto Sans font (Type0/Identity-H) with a ToUnicode CMap.
    ///
    /// The font is subset to the glyphs used by this call; if subsetting
    /// fails, the full font is embedded instead. `pos_norm` is the left
    /// baseline point in normalized displayed-page coordinates (0..1, top-left
    /// origin). `size_pt` is clamped to 4..=200 points and `color` channels to
    /// 0..=1. Newlines are ignored.
    pub fn add_text(
        &mut self,
        page: usize,
        pos_norm: (f32, f32),
        text: &str,
        size_pt: f32,
        color: (f32, f32, f32),
    ) -> Result<()> {
        let page_id = self.page_id(page)?;
        if text.trim().is_empty() {
            return Err(parse_error("text must not be empty"));
        }
        let size_pt = clamp_text_size(size_pt);
        let red = finite(color.0, 0.0).clamp(0.0, 1.0);
        let green = finite(color.1, 0.0).clamp(0.0, 1.0);
        let blue = finite(color.2, 0.0).clamp(0.0, 1.0);
        let face = Face::parse(NOTO_SANS_REGULAR, 0)
            .map_err(|err| parse_error(format!("embedded font could not be parsed: {err}")))?;
        let (glyph_old_gids, used_old_glyphs) = map_text_glyphs(&face, text)?;

        let fallback_glyph = face.glyph_index('?').map(|glyph| glyph.0);
        let mut remapper = GlyphRemapper::new();
        remapper.remap(0);
        if let Some(fallback) = fallback_glyph {
            remapper.remap(fallback);
        }
        for old_gid in used_old_glyphs.keys() {
            remapper.remap(*old_gid);
        }
        let (font_data, remapped) = match subsetter::subset(NOTO_SANS_REGULAR, 0, &remapper) {
            Ok(bytes) if Face::parse(&bytes, 0).is_ok() => (bytes, true),
            _ => (NOTO_SANS_REGULAR.to_vec(), false),
        };
        let new_glyphs: Vec<u16> = glyph_old_gids
            .iter()
            .map(|old_gid| map_glyph(remapped, &remapper, *old_gid))
            .collect();
        let used_new_glyphs: BTreeMap<u16, char> = used_old_glyphs
            .iter()
            .map(|(old_gid, ch)| (map_glyph(remapped, &remapper, *old_gid), *ch))
            .collect();

        let preferred_face = Face::parse(&font_data, 0).ok();
        let metrics = match preferred_face.as_ref() {
            Some(preferred) => font_descriptor_metrics(preferred, &face),
            None => font_descriptor_metrics(&face, &face),
        };
        let post_script_name = metrics.post_script_name.clone();
        let descriptor_id = self.build_text_font_descriptor(&metrics, &font_data)?;
        let cid_font_id = self.build_cid_font(
            &face,
            &used_old_glyphs,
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
        let cmap_id = self
            .doc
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
            Object::Array(vec![Object::Reference(cid_font_id)]),
        );
        type0.set("ToUnicode", Object::Reference(cmap_id));
        let type0_id = self
            .doc
            .try_add_object(Object::Dictionary(type0))
            .map_err(lopdf_error)?;
        let font_name = self.attach_font_resource(page_id, type0_id)?;

        let units_per_em = face.units_per_em().max(1);
        let scale_1000 = 1000.0 / f64::from(units_per_em);
        let mut advance_1000 = 0i64;
        for old_gid in &glyph_old_gids {
            let advance = face
                .glyph_hor_advance(GlyphId(*old_gid))
                .map(f64::from)
                .unwrap_or(f64::from(units_per_em));
            advance_1000 += (advance * scale_1000).round() as i64;
        }
        let width_pt = advance_1000 as f32 * size_pt / 1000.0;
        let height_units = ((f64::from(face.ascender()) - f64::from(face.descender())) * scale_1000)
            .max(1.0) as f32;
        let height_pt = (height_units * size_pt / 1000.0).max(size_pt * 0.8);

        let media_box = self.resolve_media_box(page_id)?;
        let rotation = self.page_rotation(page_id)?;
        let matrix = text_matrix(pos_norm, media_box, rotation);
        let hex = build_glyph_hex(&new_glyphs);
        let content = build_text_content(&font_name, size_pt, (red, green, blue), matrix, &hex);
        let stream_id = self.append_page_content(page_id, content.into_bytes())?;

        let stamp_id = self.next_text_stamp_id()?;
        let mut stamp = Dictionary::new();
        stamp.set("Id", Object::Integer(i64::from(stamp_id)));
        stamp.set("Text", pdf_utf16_string(text));
        stamp.set("X", Object::Real(f64::from(matrix.4)));
        stamp.set("Y", Object::Real(f64::from(matrix.5)));
        stamp.set("Size", Object::Real(f64::from(size_pt)));
        stamp.set("Color", color_array((red, green, blue)));
        stamp.set("Font", Object::string_literal(font_name.into_bytes()));
        stamp.set("Encoded", Object::string_literal(hex.into_bytes()));
        stamp.set("Width", Object::Real(f64::from(width_pt)));
        stamp.set("Height", Object::Real(f64::from(height_pt)));
        stamp.set("Rotate", Object::Integer(i64::from(rotation)));
        stamp.set("Stream", Object::Reference(stream_id));
        let mut stamps = self.page_stamp_array(page_id)?;
        stamps.push(Object::Dictionary(stamp));
        self.set_page_stamp_array(page_id, stamps)?;
        Ok(())
    }

    /// Writes the edited document atomically via a temporary sibling file.
    pub fn save(&mut self) -> Result<()> {
        save_document_atomic(&mut self.doc, &self.path)
    }

    fn merge_pdf_in_process(&mut self, other: &Path) -> Result<()> {
        let mut other_doc = match LopdfDocument::load(other) {
            Ok(document) => document,
            Err(lopdf::Error::IO(error)) if error.kind() == io::ErrorKind::NotFound => {
                return Err(CoreError::NotFound(other.display().to_string()));
            }
            Err(error) => return Err(lopdf_error(error)),
        };
        if other_doc.is_encrypted() || other_doc.trailer.has(b"Encrypt") {
            return Err(parse_error("encrypted PDFs are not supported for merging"));
        }
        let source_catalog = other_doc
            .trailer
            .get(b"Root")
            .ok()
            .and_then(|object| object.as_reference().ok());
        let (source_root, source_pages) = flatten_page_tree(&mut other_doc)?;
        let mut merged = self.doc.clone();
        merge_pages_in_process(
            &mut merged,
            &other_doc,
            &source_pages,
            source_root,
            source_catalog,
        )?;
        save_document_atomic(&mut merged, &self.path)?;
        self.doc = merged;
        Ok(())
    }

    fn merge_pdf_with_pdfunite(&mut self, other: &Path) -> Result<()> {
        let temp = unique_sibling_path(&self.path, "merge");
        let output = match Command::new("pdfunite")
            .arg(&self.path)
            .arg(other)
            .arg(&temp)
            .output()
        {
            Ok(output) => output,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(CoreError::PdfToolMissing("pdfunite".to_string()));
            }
            Err(error) => return Err(CoreError::Io(error)),
        };
        if !output.status.success() {
            let _ = fs::remove_file(&temp);
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(parse_error(format!("pdfunite failed: {}", stderr.trim())));
        }
        let merged = match LopdfDocument::load(&temp) {
            Ok(document) => document,
            Err(error) => {
                let _ = fs::remove_file(&temp);
                return Err(lopdf_error(error));
            }
        };
        if let Err(error) = fs::rename(&temp, &self.path) {
            let _ = fs::remove_file(&temp);
            return Err(CoreError::Io(error));
        }
        self.doc = merged;
        Ok(())
    }

    /// Merges another PDF after this document. Page object graphs are
    /// deep-copied in-process with `lopdf`, preserving annotations, resources,
    /// and app-created text stamp metadata. If `lopdf` cannot import the
    /// source (for example an encrypted or unsupported file), Poppler's
    /// `pdfunite` is used as a fallback.
    pub fn merge_pdf(&mut self, other: &Path) -> Result<()> {
        if !other.is_file() {
            return Err(CoreError::NotFound(other.display().to_string()));
        }
        if !self.path.is_file() {
            return Err(CoreError::NotFound(self.path.display().to_string()));
        }
        if self.merge_pdf_in_process(other).is_ok() {
            return Ok(());
        }
        self.merge_pdf_with_pdfunite(other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalized_points_map_through_rotations_with_non_square_box() {
        let media_box = (0.0, 0.0, 200.0, 400.0);
        assert_eq!(map_normalized_point((0.0, 0.0), media_box, 0), (0.0, 400.0));
        assert_eq!(map_normalized_point((1.0, 1.0), media_box, 0), (200.0, 0.0));
        assert_eq!(
            map_normalized_point((0.25, 0.5), media_box, 90),
            (100.0, 100.0)
        );
        assert_eq!(
            map_normalized_point((0.25, 0.5), media_box, 180),
            (150.0, 200.0)
        );
        assert_eq!(
            map_normalized_point((0.25, 0.5), media_box, 270),
            (100.0, 300.0)
        );
        assert_eq!(
            map_normalized_point((0.0, 0.0), (10.0, 20.0, 210.0, 420.0), 90),
            (10.0, 20.0)
        );
    }

    #[test]
    fn rotations_normalize_to_quarters() {
        assert_eq!(normalize_rotation(0), 0);
        assert_eq!(normalize_rotation(90), 90);
        assert_eq!(normalize_rotation(180), 180);
        assert_eq!(normalize_rotation(270), 270);
        assert_eq!(normalize_rotation(360), 0);
        assert_eq!(normalize_rotation(-90), 270);
        assert_eq!(normalize_rotation(450), 90);
        assert_eq!(normalize_rotation(91), 90);
    }

    #[test]
    fn page_validation_uses_one_based_ranges() {
        assert_eq!(validate_page(1, 3).unwrap(), 0);
        assert_eq!(validate_page(3, 3).unwrap(), 2);
        assert!(matches!(
            validate_page(0, 3),
            Err(CoreError::InvalidPage(0))
        ));
        assert!(matches!(
            validate_page(4, 3),
            Err(CoreError::InvalidPage(4))
        ));
        assert!(matches!(
            validate_page(1, 0),
            Err(CoreError::InvalidPage(1))
        ));
    }

    #[test]
    fn temp_sibling_names_are_unique_and_in_same_directory() {
        let path = Path::new("/tmp/example/doc.pdf");
        let first = unique_sibling_path(path, "save");
        let second = unique_sibling_path(path, "save");
        assert_ne!(first, second);
        assert_eq!(first.parent(), path.parent());
        assert_eq!(second.parent(), path.parent());
        assert!(first.file_name().is_some());
    }

    #[test]
    fn text_matrix_counter_rotates_for_page_rotation() {
        let media_box = (0.0, 0.0, 200.0, 400.0);
        assert_eq!(
            text_matrix((0.1, 0.2), media_box, 0),
            (1.0, 0.0, 0.0, 1.0, 20.0, 320.0)
        );
        assert_eq!(
            text_matrix((0.25, 0.5), media_box, 90),
            (0.0, 1.0, -1.0, 0.0, 100.0, 100.0)
        );
        assert_eq!(
            text_matrix((0.25, 0.5), media_box, 180),
            (-1.0, 0.0, 0.0, -1.0, 150.0, 200.0)
        );
        assert_eq!(
            text_matrix((0.25, 0.5), media_box, 270),
            (0.0, -1.0, 1.0, 0.0, 100.0, 300.0)
        );
    }

    #[test]
    fn unmaps_points_for_all_rotations() {
        let media_box = (0.0, 0.0, 200.0, 400.0);
        for rotation in [0, 90, 180, 270] {
            for point in [(0.1, 0.2), (0.5, 0.5), (0.9, 0.8)] {
                let pdf = map_normalized_point(point, media_box, rotation);
                let back = unmap_normalized_point(pdf, media_box, rotation);
                assert!(
                    (back.0 - point.0).abs() < 1e-4,
                    "rot {rotation} {point:?} {back:?}"
                );
                assert!(
                    (back.1 - point.1).abs() < 1e-4,
                    "rot {rotation} {point:?} {back:?}"
                );
            }
        }
    }

    #[test]
    fn clamps_text_size_and_formats_pdf_numbers() {
        assert_eq!(clamp_text_size(0.1), 4.0);
        assert_eq!(clamp_text_size(1000.0), 200.0);
        assert_eq!(clamp_text_size(f32::NAN), 14.0);
        assert_eq!(format_pdf_number(0.5), "0.5");
        assert_eq!(format_pdf_number(-0.0), "0");
        assert_eq!(format_pdf_number(12.0), "12");
    }

    #[test]
    fn to_unicode_cmap_groups_blocks_and_encodes_surrogate_pairs() {
        let entries: Vec<(u16, char)> = (0..150u16)
            .map(|index| (index + 1, char::from_u32(0x20 + u32::from(index)).unwrap()))
            .collect();
        let cmap = build_to_unicode_cmap(&entries);
        assert_eq!(cmap.matches("beginbfchar").count(), 2);
        assert!(cmap.contains("100 beginbfchar"));
        assert!(cmap.contains("50 beginbfchar"));
        let emoji = build_to_unicode_cmap(&[(7, '😀')]);
        assert!(emoji.contains("<0007> <D83DDE00>"));
    }

    #[test]
    fn utf16_string_has_bom_and_round_trips() {
        let object = pdf_utf16_string("Türkçe not");
        let decoded = lopdf::decode_text_string(&object).unwrap();
        assert_eq!(decoded, "Türkçe not");
        let bytes = object.as_str().unwrap();
        assert_eq!(&bytes[..2], &[0xFE, 0xFF]);
    }
}
