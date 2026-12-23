//! Context-menu framework: types, pure item builders, and menu placement helpers.

use std::path::{Path, PathBuf};

use gpui::{Pixels, Point, px};

use crate::format::FormatAction;
use crate::i18n::{Language, TextKey, tr, tr_args};
use crate::tabs::FileKind;

pub const CONTEXT_MENU_WIDTH: f32 = 220.0;
pub const CONTEXT_MENU_ITEM_HEIGHT: f32 = 28.0;
pub const CONTEXT_MENU_PADDING: f32 = 8.0;

/// Actions that context-menu items can trigger. Tree actions are implemented
/// in this milestone; tab/editor/clipboard entries are prepared for part 2.
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextAction {
    Open,
    NewFile,
    NewFolder,
    Rename,
    Delete,
    Duplicate,
    CopyPath,
    CopyName,
    CopyPaths,
    Refresh,
    Reveal,
    Close,
    CloseOthers,
    CloseAll,
    ExportPdf,
    ExportDocx,
    ExportPptx,
    ExportXlsx,
    ExportCsv,
    Cut,
    Copy,
    Paste,
    SelectAll,
    Format(FormatAction),
}

/// What was right-clicked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextTarget {
    Tree {
        selection: Vec<PathBuf>,
        primary: PathBuf,
        is_dir: bool,
    },
    Tab {
        path: PathBuf,
    },
    Editor,
}

/// One row in a context menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextMenuItem {
    pub label: String,
    pub action: ContextAction,
    pub enabled: bool,
    pub danger: bool,
    pub separator_before: bool,
}

/// Open context-menu state anchored at a window-space position.
#[derive(Debug, Clone, PartialEq)]
pub struct ContextMenuState {
    pub position: Point<Pixels>,
    pub items: Vec<ContextMenuItem>,
    pub target: ContextTarget,
}

fn menu_item(label: impl Into<String>, action: ContextAction) -> ContextMenuItem {
    ContextMenuItem {
        label: label.into(),
        action,
        enabled: true,
        danger: false,
        separator_before: false,
    }
}

fn separated(mut item: ContextMenuItem) -> ContextMenuItem {
    item.separator_before = true;
    item
}

fn danger(mut item: ContextMenuItem) -> ContextMenuItem {
    item.danger = true;
    item
}

fn disabled(mut item: ContextMenuItem) -> ContextMenuItem {
    item.enabled = false;
    item
}

/// Builds the file-tree context menu for the current selection.
pub fn tree_menu_items(
    language: Language,
    selection: &[PathBuf],
    primary_is_dir: bool,
    single_is_file: bool,
    single_is_exportable: bool,
) -> Vec<ContextMenuItem> {
    if selection.len() == 1 {
        let open_label = if single_is_file || !primary_is_dir {
            tr(language, TextKey::Open)
        } else {
            tr(language, TextKey::Toggle)
        };
        let mut items = vec![menu_item(open_label, ContextAction::Open)];
        if single_is_file && single_is_exportable {
            items.push(menu_item(
                tr(language, TextKey::ExportPdf),
                ContextAction::ExportPdf,
            ));
            items.push(menu_item(
                tr(language, TextKey::ExportDocx),
                ContextAction::ExportDocx,
            ));
            items.push(menu_item(
                tr(language, TextKey::ExportPptx),
                ContextAction::ExportPptx,
            ));
            items.push(menu_item(
                tr(language, TextKey::ExportXlsx),
                ContextAction::ExportXlsx,
            ));
            items.push(menu_item(
                tr(language, TextKey::ExportCsv),
                ContextAction::ExportCsv,
            ));
        }
        items.extend([
            separated(menu_item(
                tr(language, TextKey::NewFile),
                ContextAction::NewFile,
            )),
            menu_item(tr(language, TextKey::NewFolder), ContextAction::NewFolder),
            separated(menu_item(
                tr(language, TextKey::Rename),
                ContextAction::Rename,
            )),
            menu_item(tr(language, TextKey::Duplicate), ContextAction::Duplicate),
            separated(menu_item(
                tr(language, TextKey::CopyPath),
                ContextAction::CopyPath,
            )),
            menu_item(tr(language, TextKey::CopyName), ContextAction::CopyName),
            separated(menu_item(
                tr(language, TextKey::Refresh),
                ContextAction::Refresh,
            )),
            menu_item(
                tr(language, TextKey::RevealInFileManager),
                ContextAction::Reveal,
            ),
            separated(danger(menu_item(
                tr(language, TextKey::Delete),
                ContextAction::Delete,
            ))),
        ]);
        return items;
    }

    let count = selection.len().to_string();
    vec![
        menu_item(tr(language, TextKey::NewFile), ContextAction::NewFile),
        menu_item(tr(language, TextKey::NewFolder), ContextAction::NewFolder),
        separated(menu_item(
            tr(language, TextKey::Duplicate),
            ContextAction::Duplicate,
        )),
        menu_item(tr(language, TextKey::CopyPaths), ContextAction::CopyPaths),
        separated(menu_item(
            tr(language, TextKey::Refresh),
            ContextAction::Refresh,
        )),
        separated(danger(menu_item(
            tr_args(language, TextKey::DeleteNItems, &[&count]),
            ContextAction::Delete,
        ))),
    ]
}

/// Builds the tab-bar context menu.
pub fn tab_menu_items(language: Language, exportable: bool) -> Vec<ContextMenuItem> {
    let mut items = vec![
        menu_item(tr(language, TextKey::Close), ContextAction::Close),
        menu_item(
            tr(language, TextKey::CloseOthers),
            ContextAction::CloseOthers,
        ),
        menu_item(tr(language, TextKey::CloseAll), ContextAction::CloseAll),
    ];
    if exportable {
        items.push(separated(menu_item(
            tr(language, TextKey::ExportPdf),
            ContextAction::ExportPdf,
        )));
        items.push(menu_item(
            tr(language, TextKey::ExportDocx),
            ContextAction::ExportDocx,
        ));
        items.push(menu_item(
            tr(language, TextKey::ExportPptx),
            ContextAction::ExportPptx,
        ));
        items.push(menu_item(
            tr(language, TextKey::ExportXlsx),
            ContextAction::ExportXlsx,
        ));
        items.push(menu_item(
            tr(language, TextKey::ExportCsv),
            ContextAction::ExportCsv,
        ));
    }
    items.push(separated(menu_item(
        tr(language, TextKey::CopyPath),
        ContextAction::CopyPath,
    )));
    items.push(menu_item(
        tr(language, TextKey::CopyName),
        ContextAction::CopyName,
    ));
    items
}

/// Builds the editor context menu. Formatting entries are only produced for
/// Markdown editors and are disabled for read-only content.
pub fn editor_menu_items(
    language: Language,
    is_markdown: bool,
    read_only: bool,
) -> Vec<ContextMenuItem> {
    let cut = menu_item(tr(language, TextKey::Cut), ContextAction::Cut);
    let paste = menu_item(tr(language, TextKey::Paste), ContextAction::Paste);
    let mut items = vec![
        if read_only { disabled(cut) } else { cut },
        menu_item(tr(language, TextKey::Copy), ContextAction::Copy),
        if read_only { disabled(paste) } else { paste },
        menu_item(tr(language, TextKey::SelectAll), ContextAction::SelectAll),
    ];
    if !is_markdown {
        return items;
    }
    let formatting = [
        (TextKey::FormatBold, FormatAction::Bold),
        (TextKey::FormatItalic, FormatAction::Italic),
        (TextKey::FormatStrikethrough, FormatAction::Strikethrough),
        (TextKey::FormatInlineCode, FormatAction::InlineCode),
        (TextKey::FormatHeading1, FormatAction::Heading1),
        (TextKey::FormatHeading2, FormatAction::Heading2),
        (TextKey::FormatHeading3, FormatAction::Heading3),
        (TextKey::FormatBulletList, FormatAction::BulletList),
        (TextKey::FormatNumberedList, FormatAction::NumberedList),
        (TextKey::FormatTaskList, FormatAction::TaskList),
        (TextKey::FormatQuote, FormatAction::Quote),
        (TextKey::FormatCodeBlock, FormatAction::CodeBlock),
        (TextKey::FormatLink, FormatAction::Link),
    ];
    for (index, (label_key, action)) in formatting.into_iter().enumerate() {
        let mut item = menu_item(tr(language, label_key), ContextAction::Format(action));
        if read_only {
            item = disabled(item);
        }
        if index == 0 {
            item.separator_before = true;
        }
        items.push(item);
    }
    items
}

/// Builds menu items for any supported target.
pub fn items_for_target(language: Language, target: &ContextTarget) -> Vec<ContextMenuItem> {
    match target {
        ContextTarget::Tree {
            selection,
            primary,
            is_dir,
        } => {
            let single_file = selection.len() == 1 && !*is_dir;
            let exportable = single_file && FileKind::from_path(primary).is_exportable();
            tree_menu_items(language, selection, *is_dir, single_file, exportable)
        }
        ContextTarget::Tab { path } => {
            tab_menu_items(language, FileKind::from_path(path).is_exportable())
        }
        ContextTarget::Editor => editor_menu_items(language, false, false),
    }
}

/// Paths of tabs closed by "Close Others" for the tab at `keep`.
pub fn close_others_paths(tab_paths: &[PathBuf], keep: &Path) -> Vec<PathBuf> {
    tab_paths
        .iter()
        .filter(|path| path.as_path() != keep)
        .cloned()
        .collect()
}

/// Paths of all tabs closed by "Close All".
pub fn close_all_paths(tab_paths: &[PathBuf]) -> Vec<PathBuf> {
    tab_paths.to_vec()
}

/// Estimated rendered menu size used for viewport clamping.
pub fn estimated_menu_size(item_count: usize) -> (f32, f32) {
    (
        CONTEXT_MENU_WIDTH,
        CONTEXT_MENU_PADDING + item_count as f32 * CONTEXT_MENU_ITEM_HEIGHT,
    )
}

/// Clamps a desired menu anchor so the estimated menu stays inside the viewport.
pub fn clamped_menu_position(
    position: Point<Pixels>,
    item_count: usize,
    viewport_width: f32,
    viewport_height: f32,
) -> Point<Pixels> {
    let (width, height) = estimated_menu_size(item_count);
    let max_x = (viewport_width - width).max(0.0);
    let max_y = (viewport_height - height).max(0.0);
    let x = position.x.as_f32().clamp(0.0, max_x);
    let y = position.y.as_f32().clamp(0.0, max_y);
    gpui::point(px(x), px(y))
}

/// Platform family used to choose the reveal command.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevealPlatform {
    Linux,
    MacOs,
    Windows,
}

pub fn current_reveal_platform() -> RevealPlatform {
    #[cfg(target_os = "macos")]
    {
        RevealPlatform::MacOs
    }
    #[cfg(target_os = "windows")]
    {
        RevealPlatform::Windows
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        RevealPlatform::Linux
    }
}

/// Builds a shell-free command line that opens `directory` in the system file manager.
pub fn reveal_command(directory: &Path, platform: RevealPlatform) -> Vec<String> {
    let directory = directory.to_string_lossy().into_owned();
    match platform {
        RevealPlatform::Linux => vec!["xdg-open".to_string(), directory],
        RevealPlatform::MacOs => vec!["open".to_string(), directory],
        RevealPlatform::Windows => vec!["explorer".to_string(), directory],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actions(items: &[ContextMenuItem]) -> Vec<ContextAction> {
        items.iter().map(|item| item.action.clone()).collect()
    }

    #[test]
    fn single_file_menu_contains_expected_actions_and_danger_delete() {
        let selection = vec![PathBuf::from("note.md")];
        let items = tree_menu_items(Language::English, &selection, false, true, true);
        assert_eq!(
            actions(&items),
            vec![
                ContextAction::Open,
                ContextAction::ExportPdf,
                ContextAction::ExportDocx,
                ContextAction::ExportPptx,
                ContextAction::ExportXlsx,
                ContextAction::ExportCsv,
                ContextAction::NewFile,
                ContextAction::NewFolder,
                ContextAction::Rename,
                ContextAction::Duplicate,
                ContextAction::CopyPath,
                ContextAction::CopyName,
                ContextAction::Refresh,
                ContextAction::Reveal,
                ContextAction::Delete,
            ]
        );
        assert_eq!(items[0].label, "Open");
        assert_eq!(items[1].label, "Export as PDF…");
        assert_eq!(items[2].label, "Export as DOCX…");
        assert_eq!(items[3].label, "Export as PPTX…");
        assert_eq!(items[4].label, "Export as XLSX…");
        assert_eq!(items[5].label, "Export as CSV…");
        let turkish = tree_menu_items(Language::Turkish, &selection, false, true, true);
        assert_eq!(turkish[0].label, "Aç");
        assert_eq!(turkish[1].label, "PDF olarak dışa aktar…");
        assert_eq!(turkish[2].label, "DOCX olarak dışa aktar…");
        assert_eq!(turkish[3].label, "PPTX olarak dışa aktar…");
        assert_eq!(turkish[4].label, "XLSX olarak dışa aktar…");
        assert_eq!(turkish[5].label, "CSV olarak dışa aktar…");
        assert_eq!(turkish[6].label, "Yeni Dosya");
        let delete = items
            .iter()
            .find(|item| item.action == ContextAction::Delete)
            .unwrap();
        assert!(delete.danger);
        assert!(items.iter().all(|item| item.enabled));
    }

    #[test]
    fn single_directory_menu_uses_toggle_label() {
        let selection = vec![PathBuf::from("docs")];
        let items = tree_menu_items(Language::English, &selection, true, false, false);
        assert_eq!(items[0].label, "Toggle");
        assert!(!items.iter().any(|item| matches!(
            item.action,
            ContextAction::ExportPdf
                | ContextAction::ExportDocx
                | ContextAction::ExportPptx
                | ContextAction::ExportXlsx
                | ContextAction::ExportCsv
        )));
        assert_eq!(items[0].action, ContextAction::Open);
        assert!(
            items
                .iter()
                .any(|item| item.action == ContextAction::NewFolder)
        );
    }

    #[test]
    fn multi_selection_menu_has_duplicate_copy_paths_refresh_and_count() {
        let selection = vec![PathBuf::from("a.md"), PathBuf::from("dir")];
        let items = tree_menu_items(Language::English, &selection, false, false, false);
        assert_eq!(
            actions(&items),
            vec![
                ContextAction::NewFile,
                ContextAction::NewFolder,
                ContextAction::Duplicate,
                ContextAction::CopyPaths,
                ContextAction::Refresh,
                ContextAction::Delete,
            ]
        );
        assert!(
            items.iter().all(|item| !matches!(
                item.action,
                ContextAction::Rename | ContextAction::CopyPath
            ))
        );
        assert!(items.iter().any(|item| item.label == "Delete 2 items"));
        assert!(
            items
                .iter()
                .find(|item| item.action == ContextAction::Delete)
                .unwrap()
                .danger
        );
    }

    #[test]
    fn menu_position_is_clamped_to_viewport() {
        let position = gpui::point(px(1050.0), px(700.0));
        let clamped = clamped_menu_position(position, 10, 1100.0, 720.0);
        assert_eq!(clamped.x.as_f32(), 880.0);
        assert_eq!(clamped.y.as_f32(), 432.0);

        let top_left = clamped_menu_position(gpui::point(px(-20.0), px(-10.0)), 3, 800.0, 600.0);
        assert_eq!(top_left.x.as_f32(), 0.0);
        assert_eq!(top_left.y.as_f32(), 0.0);

        let tiny = clamped_menu_position(gpui::point(px(50.0), px(50.0)), 10, 100.0, 100.0);
        assert_eq!(tiny.x.as_f32(), 0.0);
        assert_eq!(tiny.y.as_f32(), 0.0);
        assert_eq!(estimated_menu_size(10), (220.0, 288.0));
    }

    #[test]
    fn reveal_commands_are_shell_free_and_platform_specific() {
        let dir = Path::new("/workspace/notes");
        assert_eq!(
            reveal_command(dir, RevealPlatform::Linux),
            vec!["xdg-open".to_string(), "/workspace/notes".to_string()]
        );
        assert_eq!(
            reveal_command(dir, RevealPlatform::MacOs),
            vec!["open".to_string(), "/workspace/notes".to_string()]
        );
        assert_eq!(
            reveal_command(dir, RevealPlatform::Windows),
            vec!["explorer".to_string(), "/workspace/notes".to_string()]
        );
    }

    #[test]
    fn items_for_target_dispatches_tree_target() {
        let target = ContextTarget::Tree {
            selection: vec![PathBuf::from("a.md")],
            primary: PathBuf::from("a.md"),
            is_dir: false,
        };
        let items = items_for_target(Language::English, &target);
        assert_eq!(
            items.first().map(|item| &item.action),
            Some(&ContextAction::Open)
        );
    }

    #[test]
    fn tab_menu_contains_close_variants_and_copy_actions() {
        let items = tab_menu_items(Language::English, true);
        assert_eq!(
            actions(&items),
            vec![
                ContextAction::Close,
                ContextAction::CloseOthers,
                ContextAction::CloseAll,
                ContextAction::ExportPdf,
                ContextAction::ExportDocx,
                ContextAction::ExportPptx,
                ContextAction::ExportXlsx,
                ContextAction::ExportCsv,
                ContextAction::CopyPath,
                ContextAction::CopyName,
            ]
        );
        assert!(items.iter().all(|item| item.enabled));
        assert!(
            items
                .iter()
                .find(|item| item.action == ContextAction::ExportPdf)
                .is_some_and(|item| item.separator_before)
        );
        assert!(
            items
                .iter()
                .find(|item| item.action == ContextAction::ExportDocx)
                .is_some_and(|item| !item.separator_before && item.label == "Export as DOCX…")
        );
        assert!(
            items
                .iter()
                .find(|item| item.action == ContextAction::ExportPptx)
                .is_some_and(|item| !item.separator_before && item.label == "Export as PPTX…")
        );
        assert!(
            items
                .iter()
                .find(|item| item.action == ContextAction::ExportXlsx)
                .is_some_and(|item| !item.separator_before && item.label == "Export as XLSX…")
        );
        assert!(
            items
                .iter()
                .find(|item| item.action == ContextAction::ExportCsv)
                .is_some_and(|item| !item.separator_before && item.label == "Export as CSV…")
        );
        assert!(
            items
                .iter()
                .find(|item| item.action == ContextAction::CopyPath)
                .is_some_and(|item| item.separator_before)
        );
        let target = ContextTarget::Tab {
            path: PathBuf::from("note.md"),
        };
        assert_eq!(
            actions(&items_for_target(Language::English, &target)),
            actions(&items)
        );
        let pdf_items = tab_menu_items(Language::English, false);
        assert!(!pdf_items.iter().any(|item| matches!(
            item.action,
            ContextAction::ExportPdf
                | ContextAction::ExportDocx
                | ContextAction::ExportPptx
                | ContextAction::ExportXlsx
                | ContextAction::ExportCsv
        )));
        let pdf_target = ContextTarget::Tab {
            path: PathBuf::from("doc.pdf"),
        };
        assert_eq!(
            actions(&items_for_target(Language::English, &pdf_target)),
            actions(&pdf_items)
        );
    }

    #[test]
    fn editor_menu_for_markdown_includes_formatting_with_separator() {
        let items = editor_menu_items(Language::English, true, false);
        assert_eq!(items.len(), 4 + 13);
        assert_eq!(
            actions(&items)[..4],
            [
                ContextAction::Cut,
                ContextAction::Copy,
                ContextAction::Paste,
                ContextAction::SelectAll,
            ]
        );
        assert!(items.iter().all(|item| item.enabled));
        assert_eq!(items[4].action, ContextAction::Format(FormatAction::Bold));
        assert!(items[4].separator_before);
        let formatting_actions: Vec<FormatAction> = items[4..]
            .iter()
            .filter_map(|item| match item.action {
                ContextAction::Format(action) => Some(action),
                _ => None,
            })
            .collect();
        assert_eq!(
            formatting_actions,
            vec![
                FormatAction::Bold,
                FormatAction::Italic,
                FormatAction::Strikethrough,
                FormatAction::InlineCode,
                FormatAction::Heading1,
                FormatAction::Heading2,
                FormatAction::Heading3,
                FormatAction::BulletList,
                FormatAction::NumberedList,
                FormatAction::TaskList,
                FormatAction::Quote,
                FormatAction::CodeBlock,
                FormatAction::Link,
            ]
        );
    }

    #[test]
    fn editor_menu_for_plain_omits_formatting() {
        let items = editor_menu_items(Language::English, false, false);
        assert_eq!(
            actions(&items),
            vec![
                ContextAction::Cut,
                ContextAction::Copy,
                ContextAction::Paste,
                ContextAction::SelectAll,
            ]
        );
        assert!(items.iter().all(|item| item.enabled));
    }

    #[test]
    fn editor_menu_disables_mutations_when_read_only() {
        let markdown = editor_menu_items(Language::English, true, true);
        assert!(
            markdown
                .iter()
                .filter(|item| matches!(item.action, ContextAction::Cut | ContextAction::Paste))
                .all(|item| !item.enabled)
        );
        assert!(
            markdown
                .iter()
                .filter(|item| matches!(
                    item.action,
                    ContextAction::Copy | ContextAction::SelectAll
                ))
                .all(|item| item.enabled)
        );
        assert!(
            markdown
                .iter()
                .filter(|item| matches!(item.action, ContextAction::Format(_)))
                .all(|item| !item.enabled)
        );

        let plain = editor_menu_items(Language::English, false, true);
        assert_eq!(plain.len(), 4);
        assert!(!plain[0].enabled);
        assert!(plain[1].enabled);
        assert!(!plain[2].enabled);
        assert!(plain[3].enabled);
    }

    #[test]
    fn close_others_and_close_all_compute_target_paths() {
        let paths = vec![
            PathBuf::from("a.md"),
            PathBuf::from("b.md"),
            PathBuf::from("c.md"),
        ];
        assert_eq!(
            close_others_paths(&paths, Path::new("b.md")),
            vec![PathBuf::from("a.md"), PathBuf::from("c.md")]
        );
        assert_eq!(close_all_paths(&paths), paths);
        assert!(close_others_paths(&[PathBuf::from("a.md")], Path::new("a.md")).is_empty());
    }
}
