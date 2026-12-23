//! In-place PDF editing: page operations, annotations, merging, and atomic save.
//!
//! Editing uses `lopdf` for page-tree and annotation manipulation. Merging uses
//! Poppler's `pdfunite` (already required for PDF preview) with a temporary
//! output in the same directory followed by an atomic rename.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use lopdf::{Dictionary, Document as LopdfDocument, Object, ObjectId, Stream, StringFormat};

use crate::error::{CoreError, Result};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);
const PAGE_TREE_DEPTH_LIMIT: usize = 256;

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

fn pdf_utf16_string(text: &str) -> Object {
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

/// A rectangle annotation kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RectKind {
    Box,
    Highlight,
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

    /// Writes the edited document atomically via a temporary sibling file.
    pub fn save(&mut self) -> Result<()> {
        let temp = unique_sibling_path(&self.path, "save");
        if let Err(error) = self.doc.save(&temp) {
            let _ = fs::remove_file(&temp);
            return Err(CoreError::Io(error));
        }
        if let Err(error) = fs::rename(&temp, &self.path) {
            let _ = fs::remove_file(&temp);
            return Err(CoreError::Io(error));
        }
        Ok(())
    }

    /// Merges another PDF after this document using Poppler's `pdfunite`,
    /// then reloads the merged document.
    pub fn merge_pdf(&mut self, other: &Path) -> Result<()> {
        if !other.is_file() {
            return Err(CoreError::NotFound(other.display().to_string()));
        }
        if !self.path.is_file() {
            return Err(CoreError::NotFound(self.path.display().to_string()));
        }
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
    fn utf16_string_has_bom_and_round_trips() {
        let object = pdf_utf16_string("Türkçe not");
        let decoded = lopdf::decode_text_string(&object).unwrap();
        assert_eq!(decoded, "Türkçe not");
        let bytes = object.as_str().unwrap();
        assert_eq!(&bytes[..2], &[0xFE, 0xFF]);
    }
}
