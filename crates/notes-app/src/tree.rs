//! Lazy file tree sidebar entity.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use gpui::prelude::*;
use gpui::{
    ClickEvent, Context, EventEmitter, IntoElement, ParentElement, Render, SharedString, Styled,
    Window, div, px,
};
use notes_core::Workspace;

use crate::tabs::FileKind;
use crate::theme::Theme;

/// Events emitted by the file tree for the app shell to handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileTreeEvent {
    /// A file row was clicked; the shell should open a tab for `path`.
    OpenFile(PathBuf),
    /// A folder row was clicked; the shell should toggle its expanded state.
    ToggleDir(PathBuf),
    /// Loading a directory failed.
    Error(String),
}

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
    selected: Option<PathBuf>,
    theme: Theme,
}

impl EventEmitter<FileTreeEvent> for FileTree {}

impl FileTree {
    pub fn new(theme: Theme) -> Self {
        Self {
            root: None,
            nodes: Vec::new(),
            expanded: HashSet::new(),
            selected: None,
            theme,
        }
    }

    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }

    pub fn set_selected(&mut self, path: Option<PathBuf>, cx: &mut Context<Self>) {
        self.selected = path;
        cx.notify();
    }

    pub fn selected_path(&self) -> Option<&Path> {
        self.selected.as_deref()
    }

    pub fn selected_node(&self) -> Option<&TreeNode> {
        let path = self.selected.as_deref()?;
        self.nodes.iter().find(|node| node.path == path)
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
        self.selected = None;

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
        self.selected =
            previous_selected.filter(|path| self.nodes.iter().any(|node| &node.path == path));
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
            for removed in removed_paths {
                self.expanded.remove(&removed);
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

    fn on_row_click(&mut self, path: PathBuf, is_dir: bool, cx: &mut Context<Self>) {
        self.selected = Some(path.clone());
        cx.notify();
        if is_dir {
            cx.emit(FileTreeEvent::ToggleDir(path));
        } else {
            cx.emit(FileTreeEvent::OpenFile(path));
        }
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
        let empty = self.root.is_some() && self.nodes.is_empty();

        let rows = self.nodes.iter().enumerate().map(|(index, node)| {
            let path = node.path.clone();
            let click_path = path.clone();
            let is_dir = node.is_dir;
            let is_selected = selected.as_deref() == Some(path.as_path());
            let row_bg = if is_selected {
                theme.selection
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
                .h(px(24.0))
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
                    style.bg(if is_selected {
                        theme.selection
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
                .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                    this.on_row_click(click_path.clone(), is_dir, cx);
                }))
        });

        div()
            .id("file-tree")
            .size_full()
            .flex()
            .flex_col()
            .overflow_y_scroll()
            .bg(theme.sidebar_bg)
            .when(empty, |element| {
                element.child(
                    div()
                        .p_3()
                        .text_sm()
                        .text_color(theme.muted_text)
                        .child("Folder is empty"),
                )
            })
            .children(rows)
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
}
