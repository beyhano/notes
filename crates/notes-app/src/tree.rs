//! Lazy file tree sidebar entity.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui::prelude::*;
use gpui::{
    ClickEvent, Context, DispatchPhase, EventEmitter, IntoElement, MouseButton, MouseDownEvent,
    ParentElement, Pixels, Point, Render, ScrollHandle, SharedString, Styled, Window, canvas, div,
    point, px,
};
use notes_core::Workspace;

use crate::tabs::FileKind;
use crate::theme::Theme;

/// Events emitted by the file tree for the app shell to handle.
#[derive(Debug, Clone, PartialEq)]
pub enum FileTreeEvent {
    /// A file row was clicked; the shell should open a tab for `path`.
    OpenFile(PathBuf),
    /// A folder row was clicked; the shell should toggle its expanded state.
    ToggleDir(PathBuf),
    /// A row was right-clicked; the shell should open the tree context menu.
    ContextMenu {
        position: Point<Pixels>,
        selection: Vec<PathBuf>,
        primary: PathBuf,
        is_dir: bool,
    },
    /// Loading a directory failed.
    Error(String),
}

/// Toggles one path in a multi-selection set, returning whether it is now selected.
pub fn toggle_selection_path(selected: &mut HashSet<PathBuf>, path: &Path) -> bool {
    if selected.remove(path) {
        false
    } else {
        selected.insert(path.to_path_buf());
        true
    }
}

/// Selects the inclusive visible-row range between `anchor` and `target`.
pub fn selection_range(paths: &[PathBuf], anchor: &Path, target: &Path) -> HashSet<PathBuf> {
    let Some(anchor_index) = paths.iter().position(|path| path == anchor) else {
        return HashSet::from([target.to_path_buf()]);
    };
    let Some(target_index) = paths.iter().position(|path| path == target) else {
        return HashSet::from([target.to_path_buf()]);
    };
    let start = anchor_index.min(target_index);
    let end = anchor_index.max(target_index);
    paths[start..=end].iter().cloned().collect()
}

fn selection_for_context_click(selected: &HashSet<PathBuf>, path: &Path) -> HashSet<PathBuf> {
    if selected.contains(path) {
        selected.clone()
    } else {
        HashSet::from([path.to_path_buf()])
    }
}

const TREE_ROW_HEIGHT: f32 = 24.0;

/// One visible row in the flattened tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeNode {
    /// Workspace-relative path.
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub depth: usize,
    pub expanded: bool,
}

/// Whether a directory entry should be hidden from the tree.
pub fn should_skip_entry(name: &str) -> bool {
    matches!(name, ".git" | "target")
}

pub struct FileTree {
    root: Option<PathBuf>,
    nodes: Vec<TreeNode>,
    expanded: HashSet<PathBuf>,
    selected: HashSet<PathBuf>,
    primary: Option<PathBuf>,
    selection_anchor: Option<PathBuf>,
    scroll_handle: ScrollHandle,
    theme: Theme,
}

impl EventEmitter<FileTreeEvent> for FileTree {}

impl FileTree {
    pub fn new(theme: Theme) -> Self {
        Self {
            root: None,
            nodes: Vec::new(),
            expanded: HashSet::new(),
            selected: HashSet::new(),
            primary: None,
            selection_anchor: None,
            scroll_handle: ScrollHandle::new(),
            theme,
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    pub fn set_selected(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        self.selected.clear();
        if let Some(path) = &path {
            self.selected.insert(path.clone());
        }
        self.primary = path.clone();
        self.selection_anchor = path;
        cx.notify();
    }

    #[allow(dead_code)]
    pub fn selected_path(&self) -> Option<&Path> {
        self.primary.as_deref()
    }

    pub fn selected_node(&self) -> Option<&TreeNode> {
        let path = self.primary.as_deref()?;
        self.nodes.iter().find(|node| node.path == path)
    }

    /// All selected paths in visible row order.
    pub fn selected_paths(&self) -> Vec<PathBuf> {
        self.nodes
            .iter()
            .filter(|node| self.selected.contains(&node.path))
            .map(|node| node.path.clone())
            .collect()
    }

    fn append_children(
        nodes: &mut Vec<TreeNode>,
        expanded: &mut HashSet<PathBuf>,
        workspace: &Workspace,
        path: &Path,
        depth: usize,
        previously_expanded: &HashSet<PathBuf>,
    ) -> notes_core::Result<()> {
        let entries = workspace.list_dir(path)?;
        for entry in entries {
            if should_skip_entry(&entry.name) {
                continue;
            }
            let entry_path = entry.path;
            let is_expanded = entry.is_dir && previously_expanded.contains(&entry_path);
            if is_expanded {
                expanded.insert(entry_path.clone());
            }
            nodes.push(TreeNode {
                path: entry_path.clone(),
                name: entry.name,
                is_dir: entry.is_dir,
                depth,
                expanded: is_expanded,
            });
            if is_expanded
                && Self::append_children(
                    nodes,
                    expanded,
                    workspace,
                    &entry_path,
                    depth + 1,
                    previously_expanded,
                )
                .is_err()
            {
                expanded.remove(&entry_path);
                if let Some(node) = nodes.iter_mut().rev().find(|node| node.path == entry_path) {
                    node.expanded = false;
                }
            }
        }
        Ok(())
    }

    /// Replaces the tree contents with the workspace root's direct children.
    pub fn set_workspace(&mut self, workspace: &Workspace, cx: &mut Context<Self>) {
        self.root = Some(workspace.root().to_path_buf());
        self.nodes.clear();
        self.expanded.clear();
        self.selected.clear();
        self.primary = None;
        self.selection_anchor = None;
        self.scroll_handle.set_offset(point(px(0.0), px(0.0)));

        let previously_expanded = HashSet::new();
        if let Err(err) = Self::append_children(
            &mut self.nodes,
            &mut self.expanded,
            workspace,
            Path::new(""),
            0,
            &previously_expanded,
        ) {
            cx.emit(FileTreeEvent::Error(format!(
                "Could not read folder: {err}"
            )));
        }
        cx.notify();
    }

    /// Reloads the tree from the workspace root, preserving expanded directories
    /// and the selection where possible.
    pub fn refresh(&mut self, workspace: &Workspace, cx: &mut Context<Self>) {
        let previously_expanded = self.expanded.clone();
        let previous_selected = self.selected.clone();
        let previous_primary = self.primary.clone();
        let previous_anchor = self.selection_anchor.clone();
        self.root = Some(workspace.root().to_path_buf());
        self.nodes.clear();
        self.expanded.clear();

        if let Err(err) = Self::append_children(
            &mut self.nodes,
            &mut self.expanded,
            workspace,
            Path::new(""),
            0,
            &previously_expanded,
        ) {
            cx.emit(FileTreeEvent::Error(format!(
                "Could not refresh folder: {err}"
            )));
        }
        let visible: HashSet<PathBuf> = self.nodes.iter().map(|node| node.path.clone()).collect();
        self.selected = previous_selected
            .into_iter()
            .filter(|path| visible.contains(path))
            .collect();
        self.primary = previous_primary.filter(|path| self.selected.contains(path));
        if self.primary.is_none() && !self.selected.is_empty() {
            self.primary = self
                .nodes
                .iter()
                .find(|node| self.selected.contains(&node.path))
                .map(|node| node.path.clone());
        }
        self.selection_anchor = previous_anchor.filter(|path| visible.contains(path));
        cx.notify();
    }

    /// Expands or collapses a folder row, lazily loading children from `workspace`.
    pub fn toggle_dir(&mut self, path: &Path, workspace: &Workspace, cx: &mut Context<Self>) {
        let Some(index) = self
            .nodes
            .iter()
            .position(|node| node.is_dir && node.path == path)
        else {
            return;
        };

        if self.expanded.contains(path) {
            let depth = self.nodes[index].depth;
            self.expanded.remove(path);
            self.nodes[index].expanded = false;

            let mut end = index + 1;
            while end < self.nodes.len() && self.nodes[end].depth > depth {
                end += 1;
            }
            let removed_paths: Vec<PathBuf> = self.nodes[index + 1..end]
                .iter()
                .map(|node| node.path.clone())
                .collect();
            for removed in &removed_paths {
                self.expanded.remove(removed);
                self.selected.remove(removed);
            }
            if self
                .primary
                .as_ref()
                .is_some_and(|primary| removed_paths.contains(primary))
            {
                self.selected.insert(path.to_path_buf());
                self.primary = Some(path.to_path_buf());
                self.selection_anchor = Some(path.to_path_buf());
            } else if self
                .selection_anchor
                .as_ref()
                .is_some_and(|anchor| removed_paths.contains(anchor))
            {
                self.selection_anchor = self.primary.clone();
            }
            self.nodes.drain(index + 1..end);
            cx.notify();
            return;
        }

        match workspace.list_dir(path) {
            Ok(entries) => {
                let depth = self.nodes[index].depth;
                self.nodes[index].expanded = true;
                self.expanded.insert(path.to_path_buf());
                let children: Vec<TreeNode> = entries
                    .into_iter()
                    .filter(|entry| !should_skip_entry(&entry.name))
                    .map(|entry| TreeNode {
                        path: entry.path,
                        name: entry.name,
                        is_dir: entry.is_dir,
                        depth: depth + 1,
                        expanded: false,
                    })
                    .collect();
                self.nodes.splice(index + 1..index + 1, children);
                cx.notify();
            }
            Err(err) => {
                cx.emit(FileTreeEvent::Error(format!(
                    "Could not open {}: {err}",
                    path.display()
                )));
            }
        }
    }

    fn on_row_click(
        &mut self,
        path: PathBuf,
        is_dir: bool,
        ctrl: bool,
        shift: bool,
        cx: &mut Context<Self>,
    ) {
        if shift {
            let visible: Vec<PathBuf> = self.nodes.iter().map(|node| node.path.clone()).collect();
            let anchor = self
                .selection_anchor
                .clone()
                .or_else(|| self.primary.clone())
                .unwrap_or_else(|| path.clone());
            self.selection_anchor = Some(anchor.clone());
            self.selected = selection_range(&visible, &anchor, &path);
            if self.selected.is_empty() {
                self.selected.insert(path.clone());
            }
            self.primary = Some(path);
            cx.notify();
            return;
        }
        if ctrl {
            let now_selected = toggle_selection_path(&mut self.selected, &path);
            if now_selected {
                self.primary = Some(path.clone());
                self.selection_anchor = Some(path);
            } else {
                if self.primary.as_deref() == Some(path.as_path()) {
                    self.primary = self
                        .nodes
                        .iter()
                        .find(|node| self.selected.contains(&node.path))
                        .map(|node| node.path.clone());
                }
                if self.selection_anchor.as_deref() == Some(path.as_path()) {
                    self.selection_anchor = self.primary.clone();
                }
            }
            cx.notify();
            return;
        }
        self.selected.clear();
        self.selected.insert(path.clone());
        self.primary = Some(path.clone());
        self.selection_anchor = Some(path.clone());
        cx.notify();
        if is_dir {
            cx.emit(FileTreeEvent::ToggleDir(path));
        } else {
            cx.emit(FileTreeEvent::OpenFile(path));
        }
    }

    fn on_row_right_click(
        &mut self,
        path: PathBuf,
        is_dir: bool,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.selected = selection_for_context_click(&self.selected, &path);
        self.selected.insert(path.clone());
        self.primary = Some(path.clone());
        if self.selection_anchor.is_none() {
            self.selection_anchor = Some(path.clone());
        }
        let selection = self.selected_paths();
        cx.notify();
        cx.emit(FileTreeEvent::ContextMenu {
            position,
            selection,
            primary: path,
            is_dir,
        });
    }
}

fn file_icon(path: &Path) -> &'static str {
    match FileKind::from_path(path) {
        FileKind::Markdown => "M",
        FileKind::Html => "<>",
        FileKind::Pdf => "P",
        FileKind::Plain => "·",
    }
}

impl Render for FileTree {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let selected = self.selected.clone();
        let primary = self.primary.clone();
        let empty = self.root.is_some() && self.nodes.is_empty();

        let rows = self.nodes.iter().enumerate().map(|(index, node)| {
            let path = node.path.clone();
            let click_path = path.clone();
            let is_dir = node.is_dir;
            let is_selected = selected.contains(&path);
            let is_primary = primary.as_deref() == Some(path.as_path());
            let row_bg = if is_selected && is_primary {
                theme.selection
            } else if is_selected {
                theme.selection.opacity(0.65)
            } else {
                theme.sidebar_bg
            };
            let arrow = if node.is_dir {
                if node.expanded { "▾" } else { "▸" }
            } else {
                " "
            };
            let icon = if node.is_dir { "" } else { file_icon(&path) };
            let row_id =
                SharedString::from(format!("tree-row-{}-{}-{}", index, node.depth, node.name));

            div()
                .id(row_id)
                .w_full()
                .h(px(TREE_ROW_HEIGHT))
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .pl(px(8.0 + node.depth as f32 * 14.0))
                .pr_2()
                .cursor_pointer()
                .text_sm()
                .text_color(theme.text)
                .bg(row_bg)
                .hover(move |style| {
                    style.bg(if is_selected && is_primary {
                        theme.selection
                    } else if is_selected {
                        theme.selection.opacity(0.65)
                    } else {
                        theme.hover_bg
                    })
                })
                .child(
                    div()
                        .w(px(14.0))
                        .flex()
                        .justify_center()
                        .text_color(theme.muted_text)
                        .child(arrow),
                )
                .child(
                    div()
                        .w(px(18.0))
                        .flex()
                        .justify_center()
                        .text_color(theme.accent)
                        .child(icon),
                )
                .child(div().flex_1().truncate().child(node.name.clone()))
                .on_click(cx.listener(move |this, event: &ClickEvent, _window, cx| {
                    let modifiers = event.modifiers();
                    let ctrl = modifiers.control || modifiers.platform;
                    this.on_row_click(click_path.clone(), is_dir, ctrl, modifiers.shift, cx);
                }))
        });

        let entity = cx.entity();
        let nodes_for_right_click = self.nodes.clone();
        let scroll_handle = self.scroll_handle.clone();
        div()
            .id("file-tree")
            .relative()
            .size_full()
            .bg(theme.sidebar_bg)
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _cx| {
                        let entity = entity.clone();
                        let nodes = nodes_for_right_click.clone();
                        let scroll_handle = scroll_handle.clone();
                        window.on_mouse_event(move |ev: &MouseDownEvent, phase, _, cx| {
                            if phase != DispatchPhase::Capture
                                || ev.button != MouseButton::Right
                                || !bounds.contains(&ev.position)
                            {
                                return;
                            }
                            let offset_y = scroll_handle.offset().y.as_f32();
                            let relative_y =
                                ev.position.y.as_f32() - bounds.top().as_f32() - offset_y;
                            if relative_y < 0.0 {
                                return;
                            }
                            let index = (relative_y / TREE_ROW_HEIGHT).floor() as usize;
                            let Some(node) = nodes.get(index) else {
                                return;
                            };
                            let path = node.path.clone();
                            let is_dir = node.is_dir;
                            let position = ev.position;
                            entity.update(cx, |this, cx| {
                                this.on_row_right_click(path, is_dir, position, cx);
                            });
                        });
                    },
                )
                .absolute()
                .top(px(0.0))
                .left(px(0.0))
                .size_full(),
            )
            .child(
                div()
                    .id("file-tree-scroll")
                    .size_full()
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll_handle)
                    .when(empty, |element| {
                        element.child(
                            div()
                                .p_3()
                                .text_sm()
                                .text_color(theme.muted_text)
                                .child("Folder is empty"),
                        )
                    })
                    .children(rows),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_entries_are_skipped() {
        assert!(should_skip_entry(".git"));
        assert!(should_skip_entry("target"));
        assert!(!should_skip_entry(".github"));
        assert!(!should_skip_entry("notes.md"));
    }

    #[test]
    fn toggle_selection_path_adds_and_removes() {
        let mut selected = HashSet::new();
        let path = Path::new("a.md");
        assert!(toggle_selection_path(&mut selected, path));
        assert!(selected.contains(path));
        assert!(!toggle_selection_path(&mut selected, path));
        assert!(!selected.contains(path));
    }

    #[test]
    fn selection_range_selects_visible_rows_inclusive() {
        let paths: Vec<PathBuf> = ["a", "b", "c", "d"]
            .into_iter()
            .map(PathBuf::from)
            .collect();
        let forward = selection_range(&paths, Path::new("b"), Path::new("d"));
        assert_eq!(
            forward,
            HashSet::from([PathBuf::from("b"), PathBuf::from("c"), PathBuf::from("d")])
        );
        let backward = selection_range(&paths, Path::new("d"), Path::new("b"));
        assert_eq!(forward, backward);
        let single = selection_range(&paths, Path::new("missing"), Path::new("c"));
        assert_eq!(single, HashSet::from([PathBuf::from("c")]));
    }

    #[test]
    fn context_click_keeps_selection_only_when_target_is_selected() {
        let selected = HashSet::from([PathBuf::from("a"), PathBuf::from("b")]);
        assert_eq!(
            selection_for_context_click(&selected, Path::new("b")),
            selected
        );
        assert_eq!(
            selection_for_context_click(&selected, Path::new("c")),
            HashSet::from([PathBuf::from("c")])
        );
    }
}
