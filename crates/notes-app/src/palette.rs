//! Command palette items, filtering, ordering, and selection helpers.

use std::path::PathBuf;

use crate::i18n::{Language, TextKey, tr, tr_args};

pub const MAX_PALETTE_ITEMS: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteAction {
    OpenFolder,
    ToggleTheme,
    ToggleSidebar,
    TogglePreview,
    ExportActivePdf,
    ExportActiveDocx,
    ExportActivePptx,
    ExportActiveXlsx,
    ExportActiveCsv,
    ConfigureSync,
    SyncNow,
    SyncStatus,
    CheckForUpdates,
    InstallUpdate,
    SetLanguage(Language),
}

impl PaletteAction {
    pub const ALL: [Self; 17] = [
        Self::OpenFolder,
        Self::ToggleTheme,
        Self::ToggleSidebar,
        Self::TogglePreview,
        Self::ExportActivePdf,
        Self::ExportActiveDocx,
        Self::ExportActivePptx,
        Self::ExportActiveXlsx,
        Self::ExportActiveCsv,
        Self::ConfigureSync,
        Self::SyncNow,
        Self::SyncStatus,
        Self::CheckForUpdates,
        Self::InstallUpdate,
        Self::SetLanguage(Language::English),
        Self::SetLanguage(Language::Turkish),
        Self::SetLanguage(Language::German),
    ];

    pub fn label(self, language: Language) -> String {
        match self {
            Self::OpenFolder => tr(language, TextKey::OpenFolder).to_string(),
            Self::ToggleTheme => tr(language, TextKey::ToggleTheme).to_string(),
            Self::ToggleSidebar => tr(language, TextKey::ToggleSidebar).to_string(),
            Self::TogglePreview => tr(language, TextKey::TogglePreview).to_string(),
            Self::ExportActivePdf => tr(language, TextKey::CommandExportActivePdf).to_string(),
            Self::ExportActiveDocx => tr(language, TextKey::CommandExportActiveDocx).to_string(),
            Self::ExportActivePptx => tr(language, TextKey::CommandExportActivePptx).to_string(),
            Self::ExportActiveXlsx => tr(language, TextKey::CommandExportActiveXlsx).to_string(),
            Self::ExportActiveCsv => tr(language, TextKey::CommandExportActiveCsv).to_string(),
            Self::ConfigureSync => tr(language, TextKey::CommandSyncConfigure).to_string(),
            Self::SyncNow => tr(language, TextKey::CommandSyncNow).to_string(),
            Self::SyncStatus => tr(language, TextKey::CommandSyncStatus).to_string(),
            Self::CheckForUpdates => tr(language, TextKey::CommandCheckForUpdates).to_string(),
            Self::InstallUpdate => tr(language, TextKey::CommandInstallUpdate).to_string(),
            Self::SetLanguage(target) => tr_args(
                language,
                TextKey::CommandSetLanguage,
                &[target.display_name()],
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteItem {
    File(PathBuf),
    Command(PaletteAction),
}

impl PaletteItem {
    pub fn title(&self, language: Language) -> String {
        match self {
            Self::File(path) => path.file_name().map_or_else(
                || path.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            ),
            Self::Command(action) => action.label(language),
        }
    }

    pub fn detail(&self, language: Language) -> String {
        match self {
            Self::File(path) => path.display().to_string(),
            Self::Command(_) => tr(language, TextKey::PaletteCommandDetail).to_string(),
        }
    }
}

/// Filters and orders palette items deterministically for a query.
///
/// With an empty query, commands come first followed by files ordered by file
/// name. With a non-empty query, file-name and command-label matches come
/// before path-only file matches, then items are ordered alphabetically by
/// title/path.
pub fn filter_palette(language: Language, query: &str, files: &[PathBuf]) -> Vec<PaletteItem> {
    let needle = query.trim().to_lowercase();
    let mut matched: Vec<(u8, String, String, PaletteItem)> = Vec::new();

    if needle.is_empty() {
        for action in PaletteAction::ALL {
            let label = action.label(language).to_lowercase();
            matched.push((0, label, String::new(), PaletteItem::Command(action)));
        }
        for file in files {
            let path_lower = file.to_string_lossy().to_lowercase();
            let name = file.file_name().map_or_else(
                || path_lower.clone(),
                |name| name.to_string_lossy().to_lowercase(),
            );
            matched.push((1, name, path_lower, PaletteItem::File(file.clone())));
        }
    } else {
        for file in files {
            let path_lower = file.to_string_lossy().to_lowercase();
            let name = file.file_name().map_or_else(
                || path_lower.clone(),
                |name| name.to_string_lossy().to_lowercase(),
            );
            let tier = if name.contains(&needle) {
                0
            } else if path_lower.contains(&needle) {
                1
            } else {
                continue;
            };
            matched.push((tier, name, path_lower, PaletteItem::File(file.clone())));
        }
        for action in PaletteAction::ALL {
            let label = action.label(language).to_lowercase();
            if label.contains(&needle) {
                matched.push((0, label, String::new(), PaletteItem::Command(action)));
            }
        }
    }

    matched.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    matched.into_iter().map(|(_, _, _, item)| item).collect()
}

pub fn next_selection(current: usize, len: usize) -> usize {
    if len == 0 { 0 } else { (current + 1) % len }
}

pub fn previous_selection(current: usize, len: usize) -> usize {
    if len == 0 {
        0
    } else {
        (current + len - 1) % len
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> Vec<PathBuf> {
        vec![
            PathBuf::from("other/note.md"),
            PathBuf::from("note/deep.md"),
            PathBuf::from("alpha.txt"),
            PathBuf::from("zeta.md"),
        ]
    }

    #[test]
    fn empty_query_lists_commands_then_sorted_files() {
        let items = filter_palette(Language::English, "", &files());
        assert_eq!(items.len(), 21);
        assert_eq!(
            &items[..17],
            &[
                PaletteItem::Command(PaletteAction::CheckForUpdates),
                PaletteItem::Command(PaletteAction::ExportActiveCsv),
                PaletteItem::Command(PaletteAction::ExportActiveDocx),
                PaletteItem::Command(PaletteAction::ExportActivePdf),
                PaletteItem::Command(PaletteAction::ExportActivePptx),
                PaletteItem::Command(PaletteAction::ExportActiveXlsx),
                PaletteItem::Command(PaletteAction::InstallUpdate),
                PaletteItem::Command(PaletteAction::SetLanguage(Language::German)),
                PaletteItem::Command(PaletteAction::SetLanguage(Language::English)),
                PaletteItem::Command(PaletteAction::SetLanguage(Language::Turkish)),
                PaletteItem::Command(PaletteAction::OpenFolder),
                PaletteItem::Command(PaletteAction::ConfigureSync),
                PaletteItem::Command(PaletteAction::SyncStatus),
                PaletteItem::Command(PaletteAction::SyncNow),
                PaletteItem::Command(PaletteAction::TogglePreview),
                PaletteItem::Command(PaletteAction::ToggleSidebar),
                PaletteItem::Command(PaletteAction::ToggleTheme),
            ]
        );
        let file_titles: Vec<String> = items[17..]
            .iter()
            .map(|item| item.title(Language::English))
            .collect();
        assert_eq!(
            file_titles,
            vec!["alpha.txt", "deep.md", "note.md", "zeta.md"]
        );
    }

    #[test]
    fn non_empty_query_orders_file_name_matches_before_path_only_matches() {
        let items = filter_palette(Language::English, "NOTE", &files());
        let paths: Vec<PathBuf> = items
            .into_iter()
            .filter_map(|item| match item {
                PaletteItem::File(path) => Some(path),
                PaletteItem::Command(_) => None,
            })
            .collect();
        assert_eq!(
            paths,
            vec![
                PathBuf::from("other/note.md"),
                PathBuf::from("note/deep.md"),
            ]
        );
    }

    #[test]
    fn commands_match_by_label_case_insensitively() {
        let items = filter_palette(Language::English, "theme", &files());
        assert!(items.contains(&PaletteItem::Command(PaletteAction::ToggleTheme)));
        assert_eq!(items.len(), 1);
        let items = filter_palette(Language::English, "toggle", &files());
        assert_eq!(
            items,
            vec![
                PaletteItem::Command(PaletteAction::TogglePreview),
                PaletteItem::Command(PaletteAction::ToggleSidebar),
                PaletteItem::Command(PaletteAction::ToggleTheme),
            ]
        );
        let language_items = filter_palette(Language::English, "language", &files());
        assert_eq!(language_items.len(), 3);
        assert!(
            language_items.contains(&PaletteItem::Command(PaletteAction::SetLanguage(
                Language::Turkish
            )))
        );
        let turkish_items = filter_palette(Language::Turkish, "dil", &files());
        assert_eq!(turkish_items.len(), 3);
        let export_items = filter_palette(Language::English, "export", &files());
        assert_eq!(
            export_items,
            vec![
                PaletteItem::Command(PaletteAction::ExportActiveCsv),
                PaletteItem::Command(PaletteAction::ExportActiveDocx),
                PaletteItem::Command(PaletteAction::ExportActivePdf),
                PaletteItem::Command(PaletteAction::ExportActivePptx),
                PaletteItem::Command(PaletteAction::ExportActiveXlsx),
            ]
        );
        assert_eq!(
            filter_palette(Language::English, "docx", &files()),
            vec![PaletteItem::Command(PaletteAction::ExportActiveDocx)]
        );
        assert_eq!(
            filter_palette(Language::English, "pptx", &files()),
            vec![PaletteItem::Command(PaletteAction::ExportActivePptx)]
        );
        assert_eq!(
            filter_palette(Language::English, "xlsx", &files()),
            vec![PaletteItem::Command(PaletteAction::ExportActiveXlsx)]
        );
        assert_eq!(
            filter_palette(Language::English, "csv", &files()),
            vec![PaletteItem::Command(PaletteAction::ExportActiveCsv)]
        );
        assert_eq!(
            filter_palette(Language::English, "sync", &files()),
            vec![
                PaletteItem::Command(PaletteAction::ConfigureSync),
                PaletteItem::Command(PaletteAction::SyncStatus),
                PaletteItem::Command(PaletteAction::SyncNow),
            ]
        );
        assert_eq!(
            filter_palette(Language::English, "configure remote", &files()),
            vec![PaletteItem::Command(PaletteAction::ConfigureSync)]
        );
    }

    #[test]
    fn sync_command_labels_are_localized() {
        assert_eq!(
            PaletteAction::ConfigureSync.label(Language::English),
            "Sync: Configure Remote…"
        );
        assert_eq!(
            PaletteAction::SyncNow.label(Language::Turkish),
            "Eşitleme: Şimdi Eşitle"
        );
        assert_eq!(
            PaletteAction::SyncStatus.label(Language::German),
            "Synchronisierung: Status anzeigen"
        );
    }

    #[test]
    fn update_command_labels_and_filtering() {
        assert_eq!(
            PaletteAction::CheckForUpdates.label(Language::English),
            "Check for Updates…"
        );
        assert_eq!(
            PaletteAction::CheckForUpdates.label(Language::Turkish),
            "Güncellemeleri Denetle…"
        );
        assert_eq!(
            PaletteAction::CheckForUpdates.label(Language::German),
            "Nach Updates suchen…"
        );
        assert_eq!(
            PaletteAction::InstallUpdate.label(Language::English),
            "Install Update"
        );
        assert_eq!(
            PaletteAction::InstallUpdate.label(Language::Turkish),
            "Güncellemeyi Kur"
        );
        assert_eq!(
            PaletteAction::InstallUpdate.label(Language::German),
            "Update installieren"
        );
        assert_eq!(
            filter_palette(Language::English, "update", &files()),
            vec![
                PaletteItem::Command(PaletteAction::CheckForUpdates),
                PaletteItem::Command(PaletteAction::InstallUpdate),
            ]
        );
    }

    #[test]
    fn unmatched_query_returns_empty() {
        assert!(filter_palette(Language::English, "does-not-exist", &files()).is_empty());
    }

    #[test]
    fn selection_helpers_wrap_and_handle_empty() {
        assert_eq!(next_selection(0, 3), 1);
        assert_eq!(next_selection(2, 3), 0);
        assert_eq!(previous_selection(0, 3), 2);
        assert_eq!(previous_selection(2, 3), 1);
        assert_eq!(next_selection(0, 0), 0);
        assert_eq!(previous_selection(5, 0), 0);
    }

    #[test]
    fn item_title_and_detail_are_readable() {
        let file = PaletteItem::File(PathBuf::from("notes/todo.md"));
        assert_eq!(file.title(Language::English), "todo.md");
        assert_eq!(file.detail(Language::English), "notes/todo.md");
        let command = PaletteItem::Command(PaletteAction::ToggleTheme);
        assert_eq!(command.title(Language::English), "Toggle Theme");
        assert_eq!(command.detail(Language::English), "Command");
        assert_eq!(command.title(Language::German), "Design umschalten");
        assert_eq!(command.detail(Language::Turkish), "Komut");
        let language_command = PaletteItem::Command(PaletteAction::SetLanguage(Language::Turkish));
        assert_eq!(
            language_command.title(Language::English),
            "Language: Türkçe"
        );
    }
}
