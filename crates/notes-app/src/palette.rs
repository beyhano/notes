//! Command palette items, filtering, ordering, and selection helpers.

use std::path::PathBuf;

pub const MAX_PALETTE_ITEMS: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaletteAction {
    OpenFolder,
    ToggleTheme,
    ToggleSidebar,
    TogglePreview,
}

impl PaletteAction {
    pub const ALL: [Self; 4] = [
        Self::OpenFolder,
        Self::ToggleTheme,
        Self::ToggleSidebar,
        Self::TogglePreview,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::OpenFolder => "Open Folder",
            Self::ToggleTheme => "Toggle Theme",
            Self::ToggleSidebar => "Toggle Sidebar",
            Self::TogglePreview => "Toggle Preview",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteItem {
    File(PathBuf),
    Command(PaletteAction),
}

impl PaletteItem {
    pub fn title(&self) -> String {
        match self {
            Self::File(path) => path.file_name().map_or_else(
                || path.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            ),
            Self::Command(action) => action.label().to_string(),
        }
    }

    pub fn detail(&self) -> String {
        match self {
            Self::File(path) => path.display().to_string(),
            Self::Command(_) => "Command".to_string(),
        }
    }
}

/// Filters and orders palette items deterministically for a query.
///
/// With an empty query, commands come first followed by files ordered by file
/// name. With a non-empty query, file-name and command-label matches come
/// before path-only file matches, then items are ordered alphabetically by
/// title/path.
pub fn filter_palette(query: &str, files: &[PathBuf]) -> Vec<PaletteItem> {
    let needle = query.trim().to_lowercase();
    let mut matched: Vec<(u8, String, String, PaletteItem)> = Vec::new();

    if needle.is_empty() {
        for action in PaletteAction::ALL {
            let label = action.label().to_lowercase();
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
            let label = action.label().to_lowercase();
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
        let items = filter_palette("", &files());
        assert_eq!(items.len(), 8);
        assert_eq!(
            &items[..4],
            &[
                PaletteItem::Command(PaletteAction::OpenFolder),
                PaletteItem::Command(PaletteAction::TogglePreview),
                PaletteItem::Command(PaletteAction::ToggleSidebar),
                PaletteItem::Command(PaletteAction::ToggleTheme),
            ]
        );
        let file_titles: Vec<String> = items[4..].iter().map(PaletteItem::title).collect();
        assert_eq!(
            file_titles,
            vec!["alpha.txt", "deep.md", "note.md", "zeta.md"]
        );
    }

    #[test]
    fn non_empty_query_orders_file_name_matches_before_path_only_matches() {
        let items = filter_palette("NOTE", &files());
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
        let items = filter_palette("theme", &files());
        assert!(items.contains(&PaletteItem::Command(PaletteAction::ToggleTheme)));
        assert_eq!(items.len(), 1);
        let items = filter_palette("toggle", &files());
        assert_eq!(
            items,
            vec![
                PaletteItem::Command(PaletteAction::TogglePreview),
                PaletteItem::Command(PaletteAction::ToggleSidebar),
                PaletteItem::Command(PaletteAction::ToggleTheme),
            ]
        );
    }

    #[test]
    fn unmatched_query_returns_empty() {
        assert!(filter_palette("does-not-exist", &files()).is_empty());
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
        assert_eq!(file.title(), "todo.md");
        assert_eq!(file.detail(), "notes/todo.md");
        let command = PaletteItem::Command(PaletteAction::ToggleTheme);
        assert_eq!(command.title(), "Toggle Theme");
        assert_eq!(command.detail(), "Command");
    }
}
