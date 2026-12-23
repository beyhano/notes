use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use lopdf::{Dictionary, Document as LopdfDocument, Object, Stream, dictionary};
use notes_core::{
    Block, CoreError, Document, ExportOptions, Inline, PdfEditSession, RectKind,
    document_to_pdf_with_options,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(name: &str) -> Self {
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("notes-pdf-edit-{name}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

struct PageSpec {
    marker: String,
    width: f32,
    height: f32,
    rotate: Option<i32>,
}

fn page(marker: &str, width: f32, height: f32) -> PageSpec {
    PageSpec {
        marker: marker.to_string(),
        width,
        height,
        rotate: None,
    }
}

fn rotated_page(marker: &str, width: f32, height: f32, rotate: i32) -> PageSpec {
    PageSpec {
        marker: marker.to_string(),
        width,
        height,
        rotate: Some(rotate),
    }
}

fn build_pdf(path: &Path, pages: &[PageSpec], inherit_media_box: bool) {
    let mut doc = LopdfDocument::with_version("1.4");
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let resources_id = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font_id },
    });
    let mut page_ids = Vec::new();
    for spec in pages {
        let content = doc.add_object(Stream::new(
            Dictionary::new(),
            format!("BT /F1 12 Tf 10 10 Td ({}) Tj ET", spec.marker).into_bytes(),
        ));
        let mut page = Dictionary::new();
        page.set("Type", Object::Name(b"Page".to_vec()));
        page.set("Parent", Object::Reference(pages_id));
        page.set("Resources", Object::Reference(resources_id));
        page.set("Contents", Object::Reference(content));
        if !inherit_media_box {
            page.set(
                "MediaBox",
                Object::Array(vec![
                    Object::Real(0.0),
                    Object::Real(0.0),
                    Object::Real(f64::from(spec.width)),
                    Object::Real(f64::from(spec.height)),
                ]),
            );
        }
        if let Some(rotate) = spec.rotate {
            page.set("Rotate", Object::Integer(i64::from(rotate)));
        }
        let page_id = doc.add_object(Object::Dictionary(page));
        page_ids.push(page_id);
    }
    let mut pages_dict = Dictionary::new();
    pages_dict.set("Type", Object::Name(b"Pages".to_vec()));
    pages_dict.set(
        "Kids",
        Object::Array(page_ids.iter().map(|id| Object::Reference(*id)).collect()),
    );
    pages_dict.set("Count", Object::Integer(page_ids.len() as i64));
    if inherit_media_box {
        pages_dict.set(
            "MediaBox",
            Object::Array(vec![
                Object::Real(0.0),
                Object::Real(0.0),
                Object::Real(300.0),
                Object::Real(500.0),
            ]),
        );
    }
    doc.objects.insert(pages_id, Object::Dictionary(pages_dict));
    let catalog = doc.add_object(dictionary! {
        "Type" => "Catalog",
        "Pages" => pages_id,
    });
    doc.trailer.set("Root", catalog);
    doc.save(path).unwrap();
}

fn page_content(doc: &LopdfDocument, page: u32) -> String {
    let page_id = *doc.get_pages().get(&page).unwrap();
    String::from_utf8_lossy(&doc.get_page_content(page_id)).into_owned()
}

fn annotations(doc: &LopdfDocument, page: u32) -> Vec<&Dictionary> {
    let page_id = *doc.get_pages().get(&page).unwrap();
    doc.get_page_annotations(page_id).unwrap()
}

fn name_of(object: &Object) -> String {
    String::from_utf8_lossy(object.as_name().unwrap()).into_owned()
}

fn page_fonts(doc: &LopdfDocument, page: u32) -> Vec<(String, lopdf::ObjectId)> {
    let page_id = *doc.get_pages().get(&page).unwrap();
    let page_dict = doc.get_dictionary(page_id).unwrap();
    let (_, resources) = doc
        .dereference(page_dict.get(b"Resources").unwrap())
        .unwrap();
    let resources = resources.as_dict().unwrap();
    let (_, fonts) = doc.dereference(resources.get(b"Font").unwrap()).unwrap();
    let fonts = fonts.as_dict().unwrap();
    fonts
        .iter()
        .map(|(name, value)| {
            (
                String::from_utf8_lossy(name).into_owned(),
                value.as_reference().unwrap(),
            )
        })
        .collect()
}

fn stream_text(doc: &LopdfDocument, id: lopdf::ObjectId) -> String {
    let stream = doc.get_object(id).unwrap().as_stream().unwrap();
    let bytes = stream.get_plain_content().unwrap();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn content_stream_ids(doc: &LopdfDocument, page: u32) -> Vec<lopdf::ObjectId> {
    let page_id = *doc.get_pages().get(&page).unwrap();
    let page_dict = doc.get_dictionary(page_id).unwrap();
    let Ok(contents) = page_dict.get(b"Contents") else {
        return Vec::new();
    };
    match contents {
        Object::Reference(id) => match doc.objects.get(id) {
            Some(Object::Array(array)) => array
                .iter()
                .filter_map(|object| object.as_reference().ok())
                .collect(),
            _ => vec![*id],
        },
        Object::Array(array) => array
            .iter()
            .filter_map(|object| object.as_reference().ok())
            .collect(),
        _ => Vec::new(),
    }
}

fn stamp_stream_ids(doc: &LopdfDocument, page: u32) -> Vec<lopdf::ObjectId> {
    let page_id = *doc.get_pages().get(&page).unwrap();
    let page_dict = doc.get_dictionary(page_id).unwrap();
    let Ok(stamps) = page_dict.get(b"NotesTextStamps") else {
        return Vec::new();
    };
    let array = match stamps {
        Object::Reference(id) => doc.objects.get(id).and_then(|o| o.as_array().ok()),
        other => other.as_array().ok(),
    };
    let Some(array) = array else {
        return Vec::new();
    };
    array
        .iter()
        .filter_map(|entry| {
            let dict = match entry {
                Object::Dictionary(dict) => dict,
                Object::Reference(id) => doc.objects.get(id).and_then(|o| o.as_dict().ok())?,
                _ => return None,
            };
            dict.get(b"Stream").ok()?.as_reference().ok()
        })
        .collect()
}

fn pdf_text(path: &Path) -> Option<String> {
    match std::process::Command::new("pdftotext")
        .arg(path)
        .arg("-")
        .output()
    {
        Ok(output) if output.status.success() => {
            Some(String::from_utf8_lossy(&output.stdout).into_owned())
        }
        _ => None,
    }
}

fn subtype(dictionary: &Dictionary) -> String {
    String::from_utf8_lossy(dictionary.get(b"Subtype").unwrap().as_name().unwrap()).into_owned()
}

fn rect_values(dictionary: &Dictionary) -> Vec<f32> {
    dictionary
        .get(b"Rect")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_float_f64().unwrap() as f32)
        .collect()
}

fn assert_close(actual: &[f32], expected: &[f32]) {
    assert_eq!(actual.len(), expected.len());
    for (a, b) in actual.iter().zip(expected) {
        assert!(
            (a - b).abs() < 0.01,
            "expected {expected:?}, got {actual:?}"
        );
    }
}

#[test]
fn delete_page_updates_count_and_refuses_last_page() {
    let dir = TempDir::new("delete");
    let path = dir.file("doc.pdf");
    build_pdf(
        &path,
        &[page("P1", 200.0, 400.0), page("P2", 300.0, 500.0)],
        false,
    );
    let mut session = PdfEditSession::open(&path).unwrap();
    assert_eq!(session.page_count(), 2);
    session.delete_page(1).unwrap();
    assert_eq!(session.page_count(), 1);
    assert!(matches!(session.delete_page(1), Err(CoreError::Parse(_))));
    assert!(matches!(
        session.delete_page(0),
        Err(CoreError::InvalidPage(0))
    ));
    assert!(matches!(
        session.delete_page(2),
        Err(CoreError::InvalidPage(2))
    ));
    session.save().unwrap();

    let reloaded = LopdfDocument::load(&path).unwrap();
    assert_eq!(reloaded.get_pages().len(), 1);
    assert!(page_content(&reloaded, 1).contains("P2"));
}

#[test]
fn rotate_page_accumulates_and_normalizes() {
    let dir = TempDir::new("rotate");
    let path = dir.file("doc.pdf");
    build_pdf(&path, &[rotated_page("P1", 200.0, 400.0, 270)], false);
    let mut session = PdfEditSession::open(&path).unwrap();
    session.rotate_page(1, 90).unwrap();
    session.save().unwrap();

    let doc = LopdfDocument::load(&path).unwrap();
    let page_id = *doc.get_pages().get(&1).unwrap();
    let rotate = doc
        .get_dictionary(page_id)
        .unwrap()
        .get(b"Rotate")
        .unwrap()
        .as_i64()
        .unwrap();
    assert_eq!(rotate, 0);

    session.rotate_page(1, -90).unwrap();
    session.rotate_page(1, -90).unwrap();
    session.save().unwrap();
    let doc = LopdfDocument::load(&path).unwrap();
    let page_id = *doc.get_pages().get(&1).unwrap();
    assert_eq!(
        doc.get_dictionary(page_id)
            .unwrap()
            .get(b"Rotate")
            .unwrap()
            .as_i64()
            .unwrap(),
        180
    );
}

#[test]
fn move_page_reorders_pages() {
    let dir = TempDir::new("move");
    let path = dir.file("doc.pdf");
    build_pdf(
        &path,
        &[
            page("P1", 200.0, 400.0),
            page("P2", 300.0, 500.0),
            page("P3", 400.0, 600.0),
        ],
        false,
    );
    let mut session = PdfEditSession::open(&path).unwrap();
    session.move_page(1, 3).unwrap();
    assert_eq!(session.page_size(1).unwrap(), (300.0, 500.0));
    session.save().unwrap();

    let doc = LopdfDocument::load(&path).unwrap();
    assert_eq!(doc.get_pages().len(), 3);
    assert!(page_content(&doc, 1).contains("P2"));
    assert!(page_content(&doc, 2).contains("P3"));
    assert!(page_content(&doc, 3).contains("P1"));
}

#[test]
fn insert_blank_page_materializes_inherited_media_box() {
    let dir = TempDir::new("insert");
    let path = dir.file("doc.pdf");
    build_pdf(&path, &[page("P1", 0.0, 0.0), page("P2", 0.0, 0.0)], true);
    let mut session = PdfEditSession::open(&path).unwrap();
    assert_eq!(session.page_size(1).unwrap(), (300.0, 500.0));
    session.insert_blank_page(1).unwrap();
    assert_eq!(session.page_count(), 3);
    assert_eq!(session.page_size(2).unwrap(), (300.0, 500.0));
    session.save().unwrap();

    let doc = LopdfDocument::load(&path).unwrap();
    assert_eq!(doc.get_pages().len(), 3);
    assert!(page_content(&doc, 1).contains("P1"));
    assert!(page_content(&doc, 2).trim().is_empty());
    assert!(page_content(&doc, 3).contains("P2"));
    let page2 = *doc.get_pages().get(&2).unwrap();
    let media_box = doc
        .get_dictionary(page2)
        .unwrap()
        .get(b"MediaBox")
        .unwrap()
        .as_array()
        .unwrap();
    let values: Vec<f32> = media_box
        .iter()
        .map(|value| value.as_float_f64().unwrap() as f32)
        .collect();
    assert_close(&values, &[0.0, 0.0, 300.0, 500.0]);
}

#[test]
fn annotations_use_rotation_mapping_and_utf16_text() {
    let dir = TempDir::new("annotations");
    let path = dir.file("doc.pdf");
    build_pdf(
        &path,
        &[
            rotated_page("P1", 200.0, 400.0, 90),
            page("P2", 200.0, 400.0),
        ],
        false,
    );
    let mut session = PdfEditSession::open(&path).unwrap();
    session
        .add_rect(1, (0.1, 0.2, 0.4, 0.5), RectKind::Box, (1.0, 0.0, 0.0))
        .unwrap();
    session
        .add_rect(
            2,
            (0.1, 0.2, 0.5, 0.4),
            RectKind::Highlight,
            (1.0, 1.0, 0.0),
        )
        .unwrap();
    session
        .add_ink(2, &[vec![(0.1, 0.2), (0.5, 0.6)]], (0.0, 0.0, 1.0), 2.0)
        .unwrap();
    let note_text = "Türkçe not 📝";
    session
        .add_note(2, (0.5, 0.5), note_text, (1.0, 0.8, 0.0))
        .unwrap();
    assert!(matches!(
        session.add_ink(2, &[], (0.0, 0.0, 0.0), 1.0),
        Err(CoreError::Parse(_))
    ));
    session.save().unwrap();

    let doc = LopdfDocument::load(&path).unwrap();
    let page1 = annotations(&doc, 1);
    assert_eq!(page1.len(), 1);
    assert_eq!(subtype(page1[0]), "Square");
    assert_close(&rect_values(page1[0]), &[40.0, 40.0, 100.0, 160.0]);
    assert_eq!(
        page1[0].get(b"Border").unwrap().as_array().unwrap().len(),
        3
    );
    assert_eq!(page1[0].get(b"F").unwrap().as_i64().unwrap(), 4);

    let page2 = annotations(&doc, 2);
    assert_eq!(page2.len(), 3);
    let highlight = page2
        .iter()
        .find(|annot| subtype(annot) == "Highlight")
        .unwrap();
    assert_close(&rect_values(highlight), &[20.0, 240.0, 100.0, 320.0]);
    let quad: Vec<f32> = highlight
        .get(b"QuadPoints")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_float_f64().unwrap() as f32)
        .collect();
    assert_close(
        &quad,
        &[20.0, 320.0, 100.0, 320.0, 20.0, 240.0, 100.0, 240.0],
    );

    let ink = page2.iter().find(|annot| subtype(annot) == "Ink").unwrap();
    assert_close(&rect_values(ink), &[18.0, 158.0, 102.0, 322.0]);
    let ink_list = ink.get(b"InkList").unwrap().as_array().unwrap();
    let first_stroke: Vec<f32> = ink_list[0]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_float_f64().unwrap() as f32)
        .collect();
    assert_close(&first_stroke, &[20.0, 320.0, 100.0, 160.0]);
    assert_eq!(
        ink.get(b"BS")
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"W")
            .unwrap()
            .as_float_f64()
            .unwrap(),
        2.0
    );

    let note = page2.iter().find(|annot| subtype(annot) == "Text").unwrap();
    assert_close(&rect_values(note), &[88.0, 188.0, 112.0, 212.0]);
    let decoded = lopdf::decode_text_string(note.get(b"Contents").unwrap()).unwrap();
    assert_eq!(decoded, note_text);
    let raw = note.get(b"Contents").unwrap().as_str().unwrap();
    assert_eq!(&raw[..2], &[0xFE, 0xFF]);
    assert_eq!(
        String::from_utf8_lossy(note.get(b"Name").unwrap().as_name().unwrap()),
        "Comment"
    );
}

#[test]
fn annotations_append_to_existing_indirect_annots_array() {
    let dir = TempDir::new("existing-annots");
    let path = dir.file("doc.pdf");
    build_pdf(&path, &[page("P1", 200.0, 400.0)], false);
    {
        let mut doc = LopdfDocument::load(&path).unwrap();
        let page_id = *doc.get_pages().get(&1).unwrap();
        let existing = doc.add_object(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Text",
            "Contents" => Object::string_literal("existing"),
        });
        let array_id = doc.add_object(Object::Array(vec![Object::Reference(existing)]));
        doc.get_dictionary_mut(page_id)
            .unwrap()
            .set("Annots", Object::Reference(array_id));
        doc.save(&path).unwrap();
    }
    let mut session = PdfEditSession::open(&path).unwrap();
    session
        .add_rect(1, (0.1, 0.1, 0.2, 0.2), RectKind::Box, (1.0, 0.0, 0.0))
        .unwrap();
    session.save().unwrap();

    let doc = LopdfDocument::load(&path).unwrap();
    assert_eq!(annotations(&doc, 1).len(), 2);
}

#[test]
fn save_is_atomic_and_leaves_no_temp_files() {
    let dir = TempDir::new("atomic");
    let path = dir.file("doc.pdf");
    build_pdf(&path, &[page("P1", 200.0, 400.0)], false);
    let mut session = PdfEditSession::open(&path).unwrap();
    session
        .add_rect(1, (0.1, 0.1, 0.3, 0.3), RectKind::Box, (0.0, 1.0, 0.0))
        .unwrap();
    session.save().unwrap();

    let entries: Vec<String> = fs::read_dir(&dir.path)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["doc.pdf".to_string()]);
    assert!(LopdfDocument::load(&path).is_ok());

    let dir2 = TempDir::new("save-failure");
    let path2 = dir2.file("doc.pdf");
    build_pdf(&path2, &[page("P1", 200.0, 400.0)], false);
    let mut session2 = PdfEditSession::open(&path2).unwrap();
    fs::remove_dir_all(&dir2.path).unwrap();
    assert!(session2.save().is_err());
}

#[test]
fn open_rejects_missing_and_garbage_files() {
    let dir = TempDir::new("invalid");
    assert!(matches!(
        PdfEditSession::open(&dir.file("missing.pdf")),
        Err(CoreError::NotFound(_)) | Err(CoreError::Io(_)) | Err(CoreError::Parse(_))
    ));
    let garbage = dir.file("garbage.pdf");
    fs::write(&garbage, b"this is not a PDF").unwrap();
    assert!(matches!(
        PdfEditSession::open(&garbage),
        Err(CoreError::Parse(_)) | Err(CoreError::Io(_))
    ));
}

#[test]
fn merge_pdf_concatenates_pages_in_process() {
    let dir = TempDir::new("merge");
    let first = dir.file("first.pdf");
    let second = dir.file("second.pdf");
    build_pdf(
        &first,
        &[page("A1", 200.0, 400.0), page("A2", 200.0, 400.0)],
        false,
    );
    build_pdf(
        &second,
        &[page("B1", 300.0, 500.0), page("B2", 300.0, 500.0)],
        false,
    );
    let mut session = PdfEditSession::open(&first).unwrap();
    session
        .merge_pdf(&second)
        .expect("in-process merge should succeed");
    assert_eq!(session.page_count(), 4);
    let doc = LopdfDocument::load(&first).unwrap();
    assert_eq!(doc.get_pages().len(), 4);
    assert!(page_content(&doc, 1).contains("A1"));
    assert!(page_content(&doc, 2).contains("A2"));
    assert!(page_content(&doc, 3).contains("B1"));
    assert!(page_content(&doc, 4).contains("B2"));
    assert!(matches!(
        session.merge_pdf(&dir.file("missing.pdf")),
        Err(CoreError::NotFound(_))
    ));
}

#[test]
fn add_text_embeds_type0_font_and_extracts_turkish() {
    let dir = TempDir::new("text");
    let path = dir.file("doc.pdf");
    build_pdf(&path, &[page("P1", 300.0, 500.0)], false);
    let original_len = fs::metadata(&path).unwrap().len() as usize;
    let mut session = PdfEditSession::open(&path).unwrap();
    let phrase = "Merhaba Dünya Şğİıöç";
    session
        .add_text(1, (0.1, 0.2), phrase, 14.0, (0.0, 0.0, 0.0))
        .unwrap();
    session.save().unwrap();

    let doc = LopdfDocument::load(&path).unwrap();
    let fonts = page_fonts(&doc, 1);
    assert_eq!(fonts.len(), 2, "original F1 plus NotesText0");
    let (font_name, font_id) = fonts
        .iter()
        .find(|(name, _)| name.starts_with("NotesText"))
        .unwrap();
    assert_eq!(font_name, "NotesText0");
    let font = doc.get_dictionary(*font_id).unwrap();
    assert_eq!(name_of(font.get(b"Type").unwrap()), "Font");
    assert_eq!(name_of(font.get(b"Subtype").unwrap()), "Type0");
    assert_eq!(name_of(font.get(b"Encoding").unwrap()), "Identity-H");
    assert!(font.get(b"BaseFont").is_ok());
    let descendant_id = font.get(b"DescendantFonts").unwrap().as_array().unwrap()[0]
        .as_reference()
        .unwrap();
    let cid = doc.get_dictionary(descendant_id).unwrap();
    assert_eq!(name_of(cid.get(b"Subtype").unwrap()), "CIDFontType2");
    assert_eq!(name_of(cid.get(b"CIDToGIDMap").unwrap()), "Identity");
    assert!(cid.get(b"W").unwrap().as_array().unwrap().len() >= 2);
    let descriptor_id = cid.get(b"FontDescriptor").unwrap().as_reference().unwrap();
    let descriptor = doc.get_dictionary(descriptor_id).unwrap();
    assert!(descriptor.get(b"FontBBox").is_ok());
    assert!(descriptor.get(b"Ascent").is_ok());
    assert!(descriptor.get(b"Descent").is_ok());
    let file_id = descriptor
        .get(b"FontFile2")
        .unwrap()
        .as_reference()
        .unwrap();
    let font_stream = doc.get_object(file_id).unwrap().as_stream().unwrap();
    let font_bytes = font_stream.get_plain_content().unwrap();
    assert!(
        font_bytes.len() < 60_000,
        "subset font should be much smaller than the 621 KB source, got {} bytes",
        font_bytes.len()
    );
    assert!(
        font_bytes.len() < 621_572,
        "subset font should be smaller than the full Noto Sans"
    );
    assert!(
        font_bytes.len() > 500,
        "subset font should still contain the used glyphs, got {} bytes",
        font_bytes.len()
    );
    assert!(
        font_bytes.starts_with(&[0x00, 0x01, 0x00, 0x00])
            || font_bytes.starts_with(b"OTTO")
            || font_bytes.starts_with(b"true")
            || font_bytes.starts_with(b"ttcf"),
        "FontFile2 should start with TrueType/OpenType magic"
    );
    let saved_len = fs::metadata(&path).unwrap().len() as usize;
    assert!(
        saved_len.saturating_sub(original_len) < 100_000,
        "a short text stamp should add well under 100 KB, added {} bytes",
        saved_len.saturating_sub(original_len)
    );

    let cmap_id = font.get(b"ToUnicode").unwrap().as_reference().unwrap();
    let cmap = stream_text(&doc, cmap_id);
    assert!(cmap.contains("beginbfchar"));
    assert!(cmap.contains("endbfchar"));
    for hex in ["015E", "011F", "0130", "0131", "00F6", "00FC", "00E7"] {
        assert!(cmap.contains(hex), "missing {hex} in ToUnicode CMap");
    }

    let content = page_content(&doc, 1);
    assert!(content.contains("BT"));
    assert!(content.contains("/NotesText0 14 Tf"));
    assert!(content.contains(" Tm"));
    assert!(content.contains(" Tj"));
    let start = content.find('<').unwrap();
    let end = content[start..].find('>').unwrap() + start;
    let hex = &content[start + 1..end];
    assert_eq!(hex.len(), phrase.chars().count() * 4);
    assert!(hex.chars().all(|ch| ch.is_ascii_hexdigit()));

    if let Some(text) = pdf_text(&path) {
        assert!(
            text.contains(phrase),
            "pdftotext should extract the stamped text, got: {text:?}"
        );
    }
    assert_eq!(notes_core::page_count(&path).unwrap(), 1);
    let rendered = notes_core::PdfRenderer::new(dir.file("cache"))
        .render_page(&path, 1, 72)
        .expect("stamped PDF should still render");
    let png = fs::read(rendered).expect("read rendered PNG");
    assert_eq!(&png[..4], b"\x89PNG");
}

#[test]
fn multiple_add_text_calls_create_independent_subsets_and_extract_both() {
    let dir = TempDir::new("text-multiple");
    let path = dir.file("doc.pdf");
    build_pdf(&path, &[page("P1", 300.0, 500.0)], false);
    let mut session = PdfEditSession::open(&path).unwrap();
    session
        .add_text(1, (0.1, 0.1), "Birinci metin", 12.0, (1.0, 0.0, 0.0))
        .unwrap();
    session
        .add_text(1, (0.1, 0.5), "İkinci metin", 12.0, (0.0, 0.0, 1.0))
        .unwrap();
    session.save().unwrap();

    let doc = LopdfDocument::load(&path).unwrap();
    let fonts = page_fonts(&doc, 1);
    let text_fonts: Vec<_> = fonts
        .iter()
        .filter(|(name, _)| name.starts_with("NotesText"))
        .collect();
    assert_eq!(text_fonts.len(), 2);
    let mut descriptors = Vec::new();
    let mut font_file_ids = Vec::new();
    for (_, font_id) in &text_fonts {
        let font = doc.get_dictionary(*font_id).unwrap();
        let cid_id = font.get(b"DescendantFonts").unwrap().as_array().unwrap()[0]
            .as_reference()
            .unwrap();
        let cid = doc.get_dictionary(cid_id).unwrap();
        let descriptor_id = cid.get(b"FontDescriptor").unwrap().as_reference().unwrap();
        descriptors.push(descriptor_id);
        let descriptor = doc.get_dictionary(descriptor_id).unwrap();
        let file_id = descriptor
            .get(b"FontFile2")
            .unwrap()
            .as_reference()
            .unwrap();
        font_file_ids.push(file_id);
        let font_stream = doc.get_object(file_id).unwrap().as_stream().unwrap();
        let font_bytes = font_stream.get_plain_content().unwrap();
        assert!(
            font_bytes.len() < 60_000,
            "each stamp should get its own small subset, got {} bytes",
            font_bytes.len()
        );
    }
    assert_ne!(
        descriptors[0], descriptors[1],
        "each text stamp should own its subset descriptor"
    );
    assert_ne!(
        font_file_ids[0], font_file_ids[1],
        "each text stamp should own its subset font stream"
    );

    let content = page_content(&doc, 1);
    assert!(content.contains("/NotesText0 12 Tf"));
    assert!(content.contains("/NotesText1 12 Tf"));
    assert!(content.contains("1 0 0 rg"));
    assert!(content.contains("0 0 1 rg"));

    if let Some(text) = pdf_text(&path) {
        assert!(text.contains("Birinci metin"), "got: {text:?}");
        assert!(text.contains("İkinci metin"), "got: {text:?}");
    }
    let rendered = notes_core::PdfRenderer::new(dir.file("cache"))
        .render_page(&path, 1, 72)
        .expect("multi-stamp PDF should render");
    let png = fs::read(rendered).expect("read rendered PNG");
    assert_eq!(&png[..4], b"\x89PNG");
}

#[test]
fn add_text_clamps_size_and_rejects_empty_or_invalid_page() {
    let dir = TempDir::new("text-errors");
    let path = dir.file("doc.pdf");
    build_pdf(
        &path,
        &[page("P1", 200.0, 400.0), page("P2", 200.0, 400.0)],
        false,
    );
    let mut session = PdfEditSession::open(&path).unwrap();
    assert!(matches!(
        session.add_text(1, (0.1, 0.1), "   ", 12.0, (0.0, 0.0, 0.0)),
        Err(CoreError::Parse(_))
    ));
    assert!(matches!(
        session.add_text(0, (0.1, 0.1), "x", 12.0, (0.0, 0.0, 0.0)),
        Err(CoreError::InvalidPage(0))
    ));
    assert!(matches!(
        session.add_text(3, (0.1, 0.1), "x", 12.0, (0.0, 0.0, 0.0)),
        Err(CoreError::InvalidPage(3))
    ));
    session
        .add_text(1, (0.1, 0.1), "small", 0.1, (2.0, -1.0, 0.5))
        .unwrap();
    session
        .add_text(2, (0.1, 0.1), "large", 1000.0, (0.0, 0.0, 0.0))
        .unwrap();
    session.save().unwrap();

    let doc = LopdfDocument::load(&path).unwrap();
    let content1 = page_content(&doc, 1);
    assert!(content1.contains("/NotesText0 4 Tf"));
    assert!(content1.contains("1 0 0.5 rg"));
    let content2 = page_content(&doc, 2);
    assert!(content2.contains("/NotesText0 200 Tf"));
}

#[test]
fn add_text_handles_non_bmp_and_missing_glyphs_gracefully() {
    let dir = TempDir::new("text-nonbmp");
    let path = dir.file("doc.pdf");
    build_pdf(&path, &[page("P1", 200.0, 400.0)], false);
    let mut session = PdfEditSession::open(&path).unwrap();
    session
        .add_text(1, (0.1, 0.1), "A😀B", 12.0, (0.0, 0.0, 0.0))
        .unwrap();
    session.save().unwrap();

    let doc = LopdfDocument::load(&path).unwrap();
    assert!(page_content(&doc, 1).contains(" Tj"));
    if let Some(text) = pdf_text(&path) {
        assert!(text.contains('A'), "got: {text:?}");
        assert!(text.contains('B'), "got: {text:?}");
    }
}

#[test]
fn add_text_on_rotated_page_uses_counter_rotated_matrix() {
    let dir = TempDir::new("text-rotate");
    let path = dir.file("doc.pdf");
    build_pdf(&path, &[rotated_page("P1", 200.0, 400.0, 90)], false);
    let mut session = PdfEditSession::open(&path).unwrap();
    session
        .add_text(1, (0.25, 0.5), "Rot", 12.0, (0.0, 0.0, 0.0))
        .unwrap();
    session.save().unwrap();

    let doc = LopdfDocument::load(&path).unwrap();
    let content = page_content(&doc, 1);
    assert!(
        content.contains("0 1 -1 0 100 100 Tm"),
        "rotated page should counter-rotate the text matrix: {content:?}"
    );
}

#[test]
fn text_stamps_list_move_and_delete_round_trip() {
    let dir = TempDir::new("text-stamps");
    let path = dir.file("doc.pdf");
    build_pdf(&path, &[page("P1", 300.0, 500.0)], false);
    let mut session = PdfEditSession::open(&path).unwrap();
    session
        .add_text(1, (0.1, 0.2), "Birinci", 14.0, (1.0, 0.0, 0.0))
        .unwrap();
    session
        .add_text(1, (0.4, 0.6), "İkinci Şğ", 14.0, (0.0, 0.0, 1.0))
        .unwrap();
    session.save().unwrap();

    let mut session = PdfEditSession::open(&path).unwrap();
    let stamps = session.list_text_stamps(1).unwrap();
    assert_eq!(stamps.len(), 2);
    assert_eq!(stamps[0].id, 1);
    assert_eq!(stamps[1].id, 2);
    assert_eq!(stamps[0].text, "Birinci");
    assert_eq!(stamps[1].text, "İkinci Şğ");
    assert!((stamps[0].pos_norm.0 - 0.1).abs() < 1e-3);
    assert!((stamps[0].pos_norm.1 - 0.2).abs() < 1e-3);
    assert!((stamps[1].pos_norm.0 - 0.4).abs() < 1e-3);
    assert!((stamps[1].pos_norm.1 - 0.6).abs() < 1e-3);
    assert_eq!(stamps[0].size_pt, 14.0);
    assert_eq!(stamps[0].color, (1.0, 0.0, 0.0));
    assert_eq!(stamps[1].color, (0.0, 0.0, 1.0));
    for stamp in &stamps {
        assert!(stamp.rect_norm.0 < stamp.rect_norm.2);
        assert!(stamp.rect_norm.1 < stamp.rect_norm.3);
        assert!(stamp.rect_norm.0 <= stamp.pos_norm.0 + 1e-3);
        assert!(stamp.rect_norm.2 >= stamp.pos_norm.0 - 1e-3);
        assert!(stamp.rect_norm.1 <= stamp.pos_norm.1 + 1e-3);
        assert!(stamp.rect_norm.3 >= stamp.pos_norm.1 - 1e-3);
    }
    let first_id = stamps[0].id;
    let second_id = stamps[1].id;

    if let Some(text) = pdf_text(&path) {
        assert!(text.contains("Birinci"), "got: {text:?}");
        assert!(text.contains("İkinci Şğ"), "got: {text:?}");
    }
    let rendered = notes_core::PdfRenderer::new(dir.file("cache"))
        .render_page(&path, 1, 72)
        .expect("two-stamp PDF should render");
    assert_eq!(&fs::read(rendered).unwrap()[..4], b"\x89PNG");

    let stream_ids_before = {
        let doc = LopdfDocument::load(&path).unwrap();
        stamp_stream_ids(&doc, 1)
    };
    assert_eq!(stream_ids_before.len(), 2);
    let second_stream_id = stream_ids_before[1];

    session.move_text_stamp(1, first_id, (0.25, 0.3)).unwrap();
    session.save().unwrap();

    let mut session = PdfEditSession::open(&path).unwrap();
    let stamps = session.list_text_stamps(1).unwrap();
    assert_eq!(stamps.len(), 2);
    let moved = stamps.iter().find(|s| s.id == first_id).unwrap();
    assert!((moved.pos_norm.0 - 0.25).abs() < 1e-3);
    assert!((moved.pos_norm.1 - 0.3).abs() < 1e-3);
    let unchanged = stamps.iter().find(|s| s.id == second_id).unwrap();
    assert!((unchanged.pos_norm.0 - 0.4).abs() < 1e-3);
    assert!((unchanged.pos_norm.1 - 0.6).abs() < 1e-3);
    let content = {
        let doc = LopdfDocument::load(&path).unwrap();
        page_content(&doc, 1)
    };
    assert!(
        content.contains("1 0 0 1 75 350 Tm"),
        "new matrix missing: {content:?}"
    );
    assert!(
        !content.contains("1 0 0 1 30 400 Tm"),
        "old matrix should be rewritten"
    );
    if let Some(text) = pdf_text(&path) {
        assert!(text.contains("Birinci"), "got: {text:?}");
        assert!(text.contains("İkinci Şğ"), "got: {text:?}");
    }

    session.delete_text_stamp(1, second_id).unwrap();
    session.save().unwrap();

    let doc = LopdfDocument::load(&path).unwrap();
    let ids_after_delete = content_stream_ids(&doc, 1);
    assert!(!ids_after_delete.contains(&second_stream_id));
    assert!(ids_after_delete.contains(&stream_ids_before[0]));
    assert_eq!(stamp_stream_ids(&doc, 1).len(), 1);
    drop(doc);

    let mut session = PdfEditSession::open(&path).unwrap();
    let stamps = session.list_text_stamps(1).unwrap();
    assert_eq!(stamps.len(), 1);
    assert_eq!(stamps[0].id, first_id);
    assert_eq!(stamps[0].text, "Birinci");
    if let Some(text) = pdf_text(&path) {
        assert!(text.contains("Birinci"), "got: {text:?}");
        assert!(
            !text.contains("İkinci Şğ"),
            "deleted text should be gone: {text:?}"
        );
    }

    session.delete_text_stamp(1, first_id).unwrap();
    session.save().unwrap();
    let session = PdfEditSession::open(&path).unwrap();
    assert!(session.list_text_stamps(1).unwrap().is_empty());
    assert_eq!(session.page_count(), 1);
    let rendered = notes_core::PdfRenderer::new(dir.file("cache"))
        .render_page(&path, 1, 72)
        .expect("page should remain renderable after deleting all stamps");
    assert_eq!(&fs::read(rendered).unwrap()[..4], b"\x89PNG");
}

#[test]
fn text_stamps_round_trip_on_rotated_page_and_rotation_change() {
    let dir = TempDir::new("text-stamps-rotated");
    let path = dir.file("doc.pdf");
    build_pdf(&path, &[rotated_page("P1", 200.0, 400.0, 90)], false);
    let mut session = PdfEditSession::open(&path).unwrap();
    session
        .add_text(1, (0.25, 0.5), "Döndür", 12.0, (0.0, 0.0, 0.0))
        .unwrap();
    session.save().unwrap();

    let mut session = PdfEditSession::open(&path).unwrap();
    let stamps = session.list_text_stamps(1).unwrap();
    assert_eq!(stamps.len(), 1);
    let id = stamps[0].id;
    assert!((stamps[0].pos_norm.0 - 0.25).abs() < 1e-3);
    assert!((stamps[0].pos_norm.1 - 0.5).abs() < 1e-3);
    assert!(stamps[0].rect_norm.0 < stamps[0].rect_norm.2);
    assert!(stamps[0].rect_norm.1 < stamps[0].rect_norm.3);

    session.move_text_stamp(1, id, (0.4, 0.3)).unwrap();
    session.save().unwrap();
    let mut session = PdfEditSession::open(&path).unwrap();
    let stamps = session.list_text_stamps(1).unwrap();
    assert_eq!(stamps.len(), 1);
    assert!((stamps[0].pos_norm.0 - 0.4).abs() < 1e-3);
    assert!((stamps[0].pos_norm.1 - 0.3).abs() < 1e-3);
    let content = {
        let doc = LopdfDocument::load(&path).unwrap();
        page_content(&doc, 1)
    };
    assert!(
        content.contains("0 1 -1 0 60 160 Tm"),
        "rotated move matrix missing: {content:?}"
    );
    let rendered = notes_core::PdfRenderer::new(dir.file("cache"))
        .render_page(&path, 1, 72)
        .expect("rotated stamped PDF should render");
    assert_eq!(&fs::read(rendered).unwrap()[..4], b"\x89PNG");

    session.delete_text_stamp(1, id).unwrap();
    session.save().unwrap();
    let session = PdfEditSession::open(&path).unwrap();
    assert!(session.list_text_stamps(1).unwrap().is_empty());

    // A stamp created on an unrotated page follows the page when it is later rotated.
    let path2 = dir.file("rotate-after.pdf");
    build_pdf(&path2, &[page("P2", 200.0, 400.0)], false);
    let mut session = PdfEditSession::open(&path2).unwrap();
    session
        .add_text(1, (0.1, 0.2), "Dön", 12.0, (0.0, 0.0, 0.0))
        .unwrap();
    session.rotate_page(1, 90).unwrap();
    session.save().unwrap();
    let mut session = PdfEditSession::open(&path2).unwrap();
    let stamps = session.list_text_stamps(1).unwrap();
    assert_eq!(stamps.len(), 1);
    // Original PDF anchor (20, 320) under a now-90° rotated page displays at (0.8, 0.1).
    assert!((stamps[0].pos_norm.0 - 0.8).abs() < 1e-3);
    assert!((stamps[0].pos_norm.1 - 0.1).abs() < 1e-3);
    let id = stamps[0].id;
    session.move_text_stamp(1, id, (0.2, 0.3)).unwrap();
    session.save().unwrap();
    let session = PdfEditSession::open(&path2).unwrap();
    let stamps = session.list_text_stamps(1).unwrap();
    assert!((stamps[0].pos_norm.0 - 0.2).abs() < 1e-3);
    assert!((stamps[0].pos_norm.1 - 0.3).abs() < 1e-3);
}

#[test]
fn text_stamp_metadata_missing_malformed_and_unknown_ids() {
    let dir = TempDir::new("text-stamps-meta");
    let path = dir.file("doc.pdf");
    build_pdf(&path, &[page("P1", 200.0, 400.0)], false);

    // No metadata yet.
    let session = PdfEditSession::open(&path).unwrap();
    assert!(session.list_text_stamps(1).unwrap().is_empty());
    assert!(matches!(
        session.list_text_stamps(0),
        Err(CoreError::InvalidPage(0))
    ));
    assert!(matches!(
        session.list_text_stamps(2),
        Err(CoreError::InvalidPage(2))
    ));
    drop(session);

    // Inject malformed entries alongside a valid id and verify graceful filtering.
    {
        let mut doc = LopdfDocument::load(&path).unwrap();
        let page_id = *doc.get_pages().get(&1).unwrap();
        let mut good = Dictionary::new();
        good.set("Id", Object::Integer(7));
        good.set("Text", Object::string_literal("kept"));
        good.set("X", Object::Real(20.0));
        good.set("Y", Object::Real(300.0));
        good.set("Size", Object::Real(12.0));
        good.set("Width", Object::Real(30.0));
        good.set("Height", Object::Real(14.0));
        good.set(
            "Color",
            Object::Array(vec![
                Object::Real(0.0),
                Object::Real(0.0),
                Object::Real(0.0),
            ]),
        );
        good.set("Rotate", Object::Integer(0));
        let mut bad = Dictionary::new();
        bad.set("Id", Object::string_literal("not-a-number"));
        doc.get_dictionary_mut(page_id).unwrap().set(
            "NotesTextStamps",
            Object::Array(vec![
                Object::Integer(5),
                Object::Dictionary(bad),
                Object::Dictionary(good),
                Object::Dictionary(Dictionary::new()),
            ]),
        );
        doc.save(&path).unwrap();
    }
    let session = PdfEditSession::open(&path).unwrap();
    let stamps = session.list_text_stamps(1).unwrap();
    assert_eq!(stamps.len(), 1);
    assert_eq!(stamps[0].id, 7);
    assert_eq!(stamps[0].text, "kept");
    drop(session);

    let mut session = PdfEditSession::open(&path).unwrap();
    assert!(matches!(
        session.move_text_stamp(1, 999, (0.5, 0.5)),
        Err(CoreError::Parse(_))
    ));
    assert!(matches!(
        session.delete_text_stamp(1, 999),
        Err(CoreError::Parse(_))
    ));
    assert!(matches!(
        session.move_text_stamp(0, 7, (0.5, 0.5)),
        Err(CoreError::InvalidPage(0))
    ));
    assert!(matches!(
        session.delete_text_stamp(2, 7),
        Err(CoreError::InvalidPage(2))
    ));
    session
        .add_text(1, (0.5, 0.5), "New", 12.0, (0.0, 0.0, 0.0))
        .unwrap();
    session.save().unwrap();
    let session = PdfEditSession::open(&path).unwrap();
    let stamps = session.list_text_stamps(1).unwrap();
    assert!(
        stamps
            .iter()
            .any(|stamp| stamp.text == "New" && stamp.id == 8)
    );
}

#[test]
fn merge_pdf_preserves_text_stamps_and_supports_editing_merged_pages() {
    let dir = TempDir::new("merge-stamps");
    let first = dir.file("a.pdf");
    let second = dir.file("b.pdf");
    build_pdf(&first, &[page("A1", 200.0, 400.0)], false);
    build_pdf(&second, &[page("B1", 300.0, 500.0)], false);
    {
        let mut session = PdfEditSession::open(&first).unwrap();
        session
            .add_text(1, (0.1, 0.2), "A STAMP", 14.0, (1.0, 0.0, 0.0))
            .unwrap();
        session.save().unwrap();
    }
    {
        let mut session = PdfEditSession::open(&second).unwrap();
        session
            .add_text(1, (0.2, 0.3), "B STAMP", 16.0, (0.0, 0.0, 1.0))
            .unwrap();
        session.save().unwrap();
    }
    let mut session = PdfEditSession::open(&first).unwrap();
    session.merge_pdf(&second).expect("merge should succeed");
    assert_eq!(session.page_count(), 2);
    assert_eq!(session.page_size(1).unwrap(), (200.0, 400.0));
    assert_eq!(session.page_size(2).unwrap(), (300.0, 500.0));
    let first_stamps = session.list_text_stamps(1).unwrap();
    assert_eq!(first_stamps.len(), 1);
    assert_eq!(first_stamps[0].text, "A STAMP");
    let first_id = first_stamps[0].id;
    let second_stamps = session.list_text_stamps(2).unwrap();
    assert_eq!(second_stamps.len(), 1);
    assert_eq!(second_stamps[0].text, "B STAMP");
    let second_id = second_stamps[0].id;

    let doc = LopdfDocument::load(&first).unwrap();
    for page in 1..=2 {
        let streams = stamp_stream_ids(&doc, page);
        assert_eq!(streams.len(), 1);
        assert!(matches!(
            doc.objects.get(&streams[0]),
            Some(Object::Stream(_))
        ));
    }
    assert_eq!(notes_core::page_count(&first).unwrap(), 2);
    if let Some(text) = pdf_text(&first) {
        assert!(text.contains("A STAMP"), "got: {text:?}");
        assert!(text.contains("B STAMP"), "got: {text:?}");
    }
    for page in 1..=2 {
        let rendered = notes_core::PdfRenderer::new(dir.file("cache"))
            .render_page(&first, page, 72)
            .expect("merged stamped PDF should render");
        let png = fs::read(rendered).expect("read rendered PNG");
        assert_eq!(&png[..4], b"\x89PNG");
    }

    session
        .move_text_stamp(2, second_id, (0.5, 0.6))
        .expect("move merged-page stamp");
    session
        .delete_text_stamp(1, first_id)
        .expect("delete original-page stamp");
    session.save().unwrap();
    drop(session);

    let reloaded = PdfEditSession::open(&first).unwrap();
    assert!(reloaded.list_text_stamps(1).unwrap().is_empty());
    let moved = reloaded.list_text_stamps(2).unwrap();
    assert_eq!(moved.len(), 1);
    assert_eq!(moved[0].id, second_id);
    assert_eq!(moved[0].text, "B STAMP");
    assert!((moved[0].pos_norm.0 - 0.5).abs() < 1e-3);
    assert!((moved[0].pos_norm.1 - 0.6).abs() < 1e-3);
    drop(reloaded);
    let doc = LopdfDocument::load(&first).unwrap();
    assert_eq!(stamp_stream_ids(&doc, 2).len(), 1);
    assert!(stamp_stream_ids(&doc, 1).is_empty());
    if let Some(text) = pdf_text(&first) {
        assert!(!text.contains("A STAMP"), "got: {text:?}");
        assert!(text.contains("B STAMP"), "got: {text:?}");
    }
    notes_core::PdfRenderer::new(dir.file("cache"))
        .render_page(&first, 2, 72)
        .expect("edited merged page should render");
}

#[test]
fn merge_pdf_preserves_external_page_sizes_order_and_content() {
    let dir = TempDir::new("merge-external");
    let first = dir.file("a.pdf");
    let second = dir.file("b.pdf");
    build_pdf(&first, &[page("A1", 200.0, 400.0)], false);
    build_pdf(
        &second,
        &[page("B1", 300.0, 500.0), page("B2", 250.0, 400.0)],
        false,
    );
    let mut session = PdfEditSession::open(&first).unwrap();
    session.merge_pdf(&second).expect("merge should succeed");
    assert_eq!(session.page_count(), 3);
    assert_eq!(session.page_size(1).unwrap(), (200.0, 400.0));
    assert_eq!(session.page_size(2).unwrap(), (300.0, 500.0));
    assert_eq!(session.page_size(3).unwrap(), (250.0, 400.0));
    let doc = LopdfDocument::load(&first).unwrap();
    assert_eq!(doc.get_pages().len(), 3);
    assert!(page_content(&doc, 1).contains("A1"));
    assert!(page_content(&doc, 2).contains("B1"));
    assert!(page_content(&doc, 3).contains("B2"));
    for page in 1..=3 {
        notes_core::PdfRenderer::new(dir.file("cache"))
            .render_page(&first, page, 72)
            .expect("merged external page should render");
    }
}

#[test]
fn merge_pdf_copies_annotations_links_resources_and_page_refs() {
    let dir = TempDir::new("merge-annot");
    let first = dir.file("a.pdf");
    build_pdf(&first, &[page("A1", 200.0, 400.0)], false);
    let exported = dir.file("export.pdf");
    let document = Document::new(vec![Block::Paragraph(vec![
        Inline::Text("See ".to_string()),
        Inline::Link {
            text: vec![Inline::Text("Example".to_string())],
            url: "https://example.com".to_string(),
        },
    ])]);
    let bytes = document_to_pdf_with_options(
        &document,
        Some("Export"),
        &ExportOptions {
            base_dir: None,
            page_numbers: false,
        },
    )
    .expect("export");
    fs::write(&exported, &bytes).unwrap();
    {
        let mut doc = LopdfDocument::load(&exported).unwrap();
        let page_id = *doc.get_pages().get(&1).unwrap();
        let annot_id = doc
            .get_dictionary(page_id)
            .unwrap()
            .get(b"Annots")
            .unwrap()
            .as_array()
            .unwrap()[0]
            .as_reference()
            .unwrap();
        doc.get_dictionary_mut(annot_id)
            .unwrap()
            .set("P", Object::Reference(page_id));
        doc.save(&exported).unwrap();
    }
    let mut session = PdfEditSession::open(&first).unwrap();
    session.merge_pdf(&exported).expect("merge should succeed");
    assert_eq!(session.page_count(), 2);
    let doc = LopdfDocument::load(&first).unwrap();
    let page2_id = *doc.get_pages().get(&2).unwrap();
    let annots = annotations(&doc, 2);
    assert_eq!(annots.len(), 1);
    let annot = annots[0];
    assert_eq!(subtype(annot), "Link");
    let action = annot.get(b"A").unwrap().as_dict().unwrap();
    assert_eq!(name_of(action.get(b"S").unwrap()), "URI");
    assert_eq!(
        action.get(b"URI").unwrap().as_str().unwrap(),
        b"https://example.com"
    );
    assert_eq!(
        annot.get(b"P").unwrap().as_reference().unwrap(),
        page2_id,
        "annotation /P should point to the new page id"
    );
    assert!(
        !page_fonts(&doc, 2).is_empty(),
        "exported page resources should be copied"
    );
    if let Some(text) = pdf_text(&first) {
        assert!(text.contains("Example"), "got: {text:?}");
    }
    notes_core::PdfRenderer::new(dir.file("cache"))
        .render_page(&first, 2, 72)
        .expect("merged annotated page should render");
}

#[test]
fn merge_pdf_invalid_other_fails_without_corrupting_current_document() {
    let dir = TempDir::new("merge-invalid");
    let first = dir.file("a.pdf");
    build_pdf(&first, &[page("A1", 200.0, 400.0)], false);
    let bad = dir.file("bad.pdf");
    fs::write(&bad, b"not a pdf at all").unwrap();
    let mut session = PdfEditSession::open(&first).unwrap();
    let result = session.merge_pdf(&bad);
    assert!(
        result.is_err(),
        "invalid source PDF should fail (in-process and pdfunite fallback)"
    );
    assert_eq!(session.page_count(), 1);
    drop(session);
    let doc = LopdfDocument::load(&first).unwrap();
    assert_eq!(doc.get_pages().len(), 1);
    assert!(page_content(&doc, 1).contains("A1"));
}
