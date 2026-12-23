//! Tab model and pure tab-list operations.

use std::path::{Path, PathBuf};

use crate::i18n::{Language, TextKey, tr};

/// The kind of file a tab displays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Markdown,
    Html,
    Pdf,
    Plain,
    Docx,
    Xlsx,
    Pptx,
    Csv,
}

impl FileKind {
    /// Determines the file kind from a path's extension.
    pub fn from_path(path: &Path) -> Self {
        let extension = path
            .extension()
            .and_then(|extension| extension.to_str())
            .map(str::to_ascii_lowercase);
        match extension.as_deref() {
            Some("md" | "markdown") => Self::Markdown,
            Some("html" | "htm") => Self::Html,
            Some("pdf") => Self::Pdf,
            Some("docx") => Self::Docx,
            Some("xlsx") => Self::Xlsx,
            Some("pptx") => Self::Pptx,
            Some("csv") => Self::Csv,
            _ => Self::Plain,
        }
    }

    /// Returns whether this kind can be exported to PDF.
    pub fn is_exportable(self) -> bool {
        !matches!(self, Self::Pdf)
    }

    pub fn label(self, language: Language) -> &'static str {
        match self {
            Self::Markdown => tr(language, TextKey::FileKindMarkdown),
            Self::Html => tr(language, TextKey::FileKindHtml),
            Self::Pdf => tr(language, TextKey::FileKindPdf),
            Self::Plain => tr(language, TextKey::FileKindPlain),
            Self::Docx => tr(language, TextKey::FileKindDocx),
            Self::Xlsx => tr(language, TextKey::FileKindXlsx),
            Self::Pptx => tr(language, TextKey::FileKindPptx),
            Self::Csv => tr(language, TextKey::FileKindCsv),
        }
    }
}

/// An open file tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tab {
    /// Workspace-relative path of the file.
    pub path: PathBuf,
    pub kind: FileKind,
    pub dirty: bool,
}

impl Tab {
    pub fn new(path: PathBuf) -> Self {
        let kind = FileKind::from_path(&path);
        Self {
            path,
            kind,
            dirty: false,
        }
    }
}

/// Opens a file, focusing an existing tab or appending a new one.
///
/// Returns the index of the active tab.
pub fn open_file(tabs: &mut Vec<Tab>, active: &mut Option<usize>, path: PathBuf) -> usize {
    if let Some(index) = tabs.iter().position(|tab| tab.path == path) {
        *active = Some(index);
        return index;
    }
    tabs.push(Tab::new(path));
    let index = tabs.len() - 1;
    *active = Some(index);
    index
}

/// Closes the tab at `index`, choosing a sensible neighbor as the new active tab.
///
/// Returns the new active tab index, if any.
pub fn close_tab(tabs: &mut Vec<Tab>, active: &mut Option<usize>, index: usize) -> Option<usize> {
    if index >= tabs.len() {
        return *active;
    }
    tabs.remove(index);
    if tabs.is_empty() {
        *active = None;
        return None;
    }

    let new_active = match *active {
        None => None,
        Some(active_index) if active_index == index => {
            if index < tabs.len() {
                Some(index)
            } else {
                Some(tabs.len() - 1)
            }
        }
        Some(active_index) if active_index > index => Some(active_index - 1),
        Some(active_index) => Some(active_index),
    };
    *active = new_active;
    new_active
}

/// Moves to the next tab, wrapping around at the end.
pub fn next_tab(tabs: &[Tab], active: Option<usize>) -> Option<usize> {
    if tabs.is_empty() {
        return None;
    }
    Some(match active {
        Some(index) if index + 1 < tabs.len() => index + 1,
        Some(_) => 0,
        None => 0,
    })
}

/// Moves to the previous tab, wrapping around at the start.
pub fn prev_tab(tabs: &[Tab], active: Option<usize>) -> Option<usize> {
    if tabs.is_empty() {
        return None;
    }
    Some(match active {
        Some(index) if index > 0 && index < tabs.len() => index - 1,
        Some(_) => tabs.len() - 1,
        None => tabs.len() - 1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(path: &str) -> Tab {
        Tab::new(PathBuf::from(path))
    }

    #[test]
    fn file_kind_maps_extensions() {
        assert_eq!(
            FileKind::from_path(Path::new("note.md")),
            FileKind::Markdown
        );
        assert_eq!(
            FileKind::from_path(Path::new("dir/note.MARKDOWN")),
            FileKind::Markdown
        );
        assert_eq!(FileKind::from_path(Path::new("page.html")), FileKind::Html);
        assert_eq!(FileKind::from_path(Path::new("page.HTM")), FileKind::Html);
        assert_eq!(FileKind::from_path(Path::new("doc.pdf")), FileKind::Pdf);
        assert_eq!(FileKind::from_path(Path::new("doc.docx")), FileKind::Docx);
        assert_eq!(FileKind::from_path(Path::new("doc.DOCX")), FileKind::Docx);
        assert_eq!(FileKind::from_path(Path::new("book.xlsx")), FileKind::Xlsx);
        assert_eq!(FileKind::from_path(Path::new("deck.pptx")), FileKind::Pptx);
        assert_eq!(FileKind::from_path(Path::new("data.csv")), FileKind::Csv);
        assert_eq!(FileKind::from_path(Path::new("data.CSV")), FileKind::Csv);
        assert_eq!(FileKind::from_path(Path::new("main.rs")), FileKind::Plain);
        assert_eq!(FileKind::from_path(Path::new("README")), FileKind::Plain);
        assert_eq!(FileKind::Plain.label(Language::English), "Plain text");
        assert_eq!(FileKind::Plain.label(Language::Turkish), "Düz metin");
        assert_eq!(FileKind::Plain.label(Language::German), "Nur Text");
        assert_eq!(FileKind::Docx.label(Language::English), "Word Document");
        assert_eq!(FileKind::Docx.label(Language::Turkish), "Word Belgesi");
        assert_eq!(FileKind::Xlsx.label(Language::German), "Excel-Tabelle");
        assert_eq!(FileKind::Pptx.label(Language::Turkish), "PowerPoint Sunumu");
        assert_eq!(FileKind::Csv.label(Language::English), "CSV Spreadsheet");
        assert_eq!(FileKind::Csv.label(Language::Turkish), "CSV Tablosu");
        assert_eq!(FileKind::Csv.label(Language::German), "CSV-Tabelle");
        assert!(FileKind::Markdown.is_exportable());
        assert!(FileKind::Plain.is_exportable());
        assert!(FileKind::Csv.is_exportable());
        assert!(!FileKind::Pdf.is_exportable());
    }

    #[test]
    fn open_file_appends_and_activates() {
        let mut tabs = Vec::new();
        let mut active = None;

        assert_eq!(open_file(&mut tabs, &mut active, PathBuf::from("a.md")), 0);
        assert_eq!(active, Some(0));

        assert_eq!(
            open_file(&mut tabs, &mut active, PathBuf::from("b.html")),
            1
        );
        assert_eq!(active, Some(1));
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[1].kind, FileKind::Html);
    }

    #[test]
    fn open_file_focuses_existing_tab_without_duplicating() {
        let mut tabs = Vec::new();
        let mut active = None;
        open_file(&mut tabs, &mut active, PathBuf::from("a.md"));
        open_file(&mut tabs, &mut active, PathBuf::from("b.md"));

        let index = open_file(&mut tabs, &mut active, PathBuf::from("a.md"));
        assert_eq!(index, 0);
        assert_eq!(active, Some(0));
        assert_eq!(tabs.len(), 2);
    }

    #[test]
    fn close_active_tab_prefers_next_then_previous() {
        let mut tabs = vec![tab("a.md"), tab("b.md"), tab("c.md")];
        let mut active = Some(1);
        assert_eq!(close_tab(&mut tabs, &mut active, 1), Some(1));
        assert_eq!(active, Some(1));
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[1].path, PathBuf::from("c.md"));

        assert_eq!(close_tab(&mut tabs, &mut active, 1), Some(0));
        assert_eq!(active, Some(0));
        assert_eq!(tabs[0].path, PathBuf::from("a.md"));
    }

    #[test]
    fn close_inactive_tab_adjusts_active_index() {
        let mut tabs = vec![tab("a.md"), tab("b.md"), tab("c.md")];
        let mut active = Some(2);
        assert_eq!(close_tab(&mut tabs, &mut active, 0), Some(1));
        assert_eq!(active, Some(1));
        assert_eq!(tabs[1].path, PathBuf::from("c.md"));
    }

    #[test]
    fn close_last_tab_clears_active() {
        let mut tabs = vec![tab("a.md")];
        let mut active = Some(0);
        assert_eq!(close_tab(&mut tabs, &mut active, 0), None);
        assert_eq!(active, None);
        assert!(tabs.is_empty());
    }

    #[test]
    fn close_out_of_range_is_a_noop() {
        let mut tabs = vec![tab("a.md")];
        let mut active = Some(0);
        assert_eq!(close_tab(&mut tabs, &mut active, 9), Some(0));
        assert_eq!(tabs.len(), 1);
    }

    #[test]
    fn next_and_prev_tab_wrap_around() {
        let tabs = vec![tab("a.md"), tab("b.md"), tab("c.md")];
        assert_eq!(next_tab(&tabs, Some(0)), Some(1));
        assert_eq!(next_tab(&tabs, Some(2)), Some(0));
        assert_eq!(next_tab(&tabs, None), Some(0));
        assert_eq!(prev_tab(&tabs, Some(2)), Some(1));
        assert_eq!(prev_tab(&tabs, Some(0)), Some(2));
        assert_eq!(prev_tab(&tabs, None), Some(2));
    }

    #[test]
    fn next_and_prev_on_empty_tabs_return_none() {
        let tabs: Vec<Tab> = Vec::new();
        assert_eq!(next_tab(&tabs, Some(0)), None);
        assert_eq!(prev_tab(&tabs, None), None);
    }

    #[test]
    fn tab_new_sets_kind_and_clean_state() {
        let tab = Tab::new(PathBuf::from("notes/todo.markdown"));
        assert_eq!(tab.kind, FileKind::Markdown);
        assert!(!tab.dirty);
    }
}
