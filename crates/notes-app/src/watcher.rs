//! Filesystem watching for the open workspace.
//!
//! `WorkspaceWatcher` wraps a `notify` recursive watcher and forwards
//! normalized workspace-relative path events over a channel. The shell polls
//! the channel on a debounce timer so bursts of filesystem events are
//! coalesced before the UI reacts. Pure helpers for path filtering,
//! coalescing, and external-change decisions are unit tested.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

/// Kind of filesystem change relevant to the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FsEventKind {
    Changed,
    Removed,
}

/// A normalized, workspace-relative path event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathEvent {
    pub path: PathBuf,
    pub kind: FsEventKind,
}

/// Result of reading an open editable file from disk after a change event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiskRead {
    Content(String),
    NotFound,
    Error(String),
}

/// Action to take for an open editable tab after an external change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditAction {
    None,
    Reload { content: String },
    MarkClean,
    WarnConflict,
    WarnDeleted,
    WarnError,
}

/// Keeps the underlying `notify` watcher alive while the workspace is open.
pub struct WorkspaceWatcher {
    _watcher: RecommendedWatcher,
}

impl WorkspaceWatcher {
    /// Starts a recursive watcher on `root`. Returns the watcher guard and a
    /// channel of normalized workspace-relative path events.
    pub fn start(root: PathBuf) -> Result<(Self, Receiver<PathEvent>), String> {
        let watch_root = std::fs::canonicalize(&root)
            .or_else(|_| std::path::absolute(&root))
            .unwrap_or_else(|_| root.clone());
        let (sender, receiver) = channel();
        let callback_root = watch_root.clone();
        let mut watcher =
            notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
                let Ok(event) = result else {
                    return;
                };
                let kind = match event.kind {
                    EventKind::Access(_) => return,
                    EventKind::Remove(_) => FsEventKind::Removed,
                    EventKind::Create(_)
                    | EventKind::Modify(_)
                    | EventKind::Any
                    | EventKind::Other => FsEventKind::Changed,
                };
                for path in event.paths {
                    if let Some(relative) = normalize_event_path(&callback_root, &path) {
                        let _ = sender.send(PathEvent {
                            path: relative,
                            kind,
                        });
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        watcher
            .watch(&watch_root, RecursiveMode::Recursive)
            .map_err(|error| error.to_string())?;
        Ok((Self { _watcher: watcher }, receiver))
    }
}

/// Normalizes an event path to a workspace-relative path, rejecting paths
/// outside the workspace and any path containing `.git` or `target`.
pub fn normalize_event_path(root: &Path, path: &Path) -> Option<PathBuf> {
    let relative = if path.is_absolute() {
        path.strip_prefix(root).ok()?
    } else {
        path
    };
    let mut normalized = PathBuf::new();
    for component in relative.components() {
        match component {
            Component::Normal(part) => {
                let name = part.to_string_lossy();
                if name == ".git" || name == "target" {
                    return None;
                }
                normalized.push(part);
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if normalized.as_os_str().is_empty() {
        None
    } else {
        Some(normalized)
    }
}

/// Deduplicates events by path, keeping the latest kind for each path and
/// preserving first-seen order.
pub fn coalesce_events(events: impl IntoIterator<Item = PathEvent>) -> Vec<PathEvent> {
    let mut order: Vec<PathBuf> = Vec::new();
    let mut latest: HashMap<PathBuf, FsEventKind> = HashMap::new();
    for event in events {
        if latest.insert(event.path.clone(), event.kind).is_none() {
            order.push(event.path);
        }
    }
    order
        .into_iter()
        .filter_map(|path| latest.remove(&path).map(|kind| PathEvent { path, kind }))
        .collect()
}

/// Whether an event targets `target` (exact path match, or a removed
/// directory ancestor of the target).
pub fn event_affects_target(event: &PathEvent, target: &Path) -> bool {
    event.path == target || (event.kind == FsEventKind::Removed && target.starts_with(&event.path))
}

/// Decides what to do with an open editable tab after an external change.
pub fn decide_editable_change(
    disk: &DiskRead,
    user_content: &str,
    saved_content: &str,
    dirty: bool,
) -> EditAction {
    match disk {
        DiskRead::Content(new_content) => {
            if dirty {
                if new_content == user_content {
                    EditAction::MarkClean
                } else {
                    EditAction::WarnConflict
                }
            } else if new_content != saved_content {
                EditAction::Reload {
                    content: new_content.clone(),
                }
            } else {
                EditAction::None
            }
        }
        DiskRead::NotFound => EditAction::WarnDeleted,
        DiskRead::Error(_) => EditAction::WarnError,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(path: &str, kind: FsEventKind) -> PathEvent {
        PathEvent {
            path: PathBuf::from(path),
            kind,
        }
    }

    #[test]
    fn normalizes_workspace_paths_and_filters_ignored_directories() {
        let root = Path::new("/tmp/workspace");
        assert_eq!(
            normalize_event_path(root, Path::new("/tmp/workspace/note.md")),
            Some(PathBuf::from("note.md"))
        );
        assert_eq!(
            normalize_event_path(root, Path::new("/tmp/workspace/dir/sub.md")),
            Some(PathBuf::from("dir/sub.md"))
        );
        assert_eq!(
            normalize_event_path(root, Path::new("dir/note.md")),
            Some(PathBuf::from("dir/note.md"))
        );
        assert_eq!(
            normalize_event_path(root, Path::new("/tmp/other/note.md")),
            None
        );
        assert_eq!(
            normalize_event_path(root, Path::new("/tmp/workspace/.git/HEAD")),
            None
        );
        assert_eq!(
            normalize_event_path(root, Path::new("/tmp/workspace/target/debug/app")),
            None
        );
        assert_eq!(
            normalize_event_path(root, Path::new("/tmp/workspace/../outside.md")),
            None
        );
        assert_eq!(normalize_event_path(root, root), None);
        assert_eq!(
            normalize_event_path(root, Path::new("/tmp/workspace/./note.md")),
            Some(PathBuf::from("note.md"))
        );
    }

    #[test]
    fn coalesces_duplicate_paths_with_latest_kind() {
        let coalesced = coalesce_events([
            event("a.md", FsEventKind::Changed),
            event("b.md", FsEventKind::Changed),
            event("a.md", FsEventKind::Removed),
            event("c.md", FsEventKind::Changed),
            event("b.md", FsEventKind::Removed),
        ]);
        assert_eq!(
            coalesced,
            vec![
                event("a.md", FsEventKind::Removed),
                event("b.md", FsEventKind::Removed),
                event("c.md", FsEventKind::Changed),
            ]
        );
        assert!(coalesce_events([]).is_empty());
    }

    #[test]
    fn editable_decisions_cover_clean_dirty_external_save_and_errors() {
        assert_eq!(
            decide_editable_change(&DiskRead::Content("new".to_string()), "old", "old", false),
            EditAction::Reload {
                content: "new".to_string()
            }
        );
        assert_eq!(
            decide_editable_change(&DiskRead::Content("old".to_string()), "old", "old", false),
            EditAction::None
        );
        assert_eq!(
            decide_editable_change(
                &DiskRead::Content("disk".to_string()),
                "user edit",
                "old",
                true
            ),
            EditAction::WarnConflict
        );
        assert_eq!(
            decide_editable_change(
                &DiskRead::Content("old".to_string()),
                "user edit",
                "old",
                true
            ),
            EditAction::WarnConflict
        );
        assert_eq!(
            decide_editable_change(
                &DiskRead::Content("user edit".to_string()),
                "user edit",
                "old",
                true
            ),
            EditAction::MarkClean
        );
        assert_eq!(
            decide_editable_change(&DiskRead::NotFound, "user edit", "old", true),
            EditAction::WarnDeleted
        );
        assert_eq!(
            decide_editable_change(
                &DiskRead::Error("too large".to_string()),
                "user edit",
                "old",
                true
            ),
            EditAction::WarnError
        );
    }

    #[test]
    fn event_matching_handles_exact_and_removed_ancestor_paths() {
        let changed = event("dir", FsEventKind::Changed);
        let removed = event("dir", FsEventKind::Removed);
        assert!(event_affects_target(&changed, Path::new("dir")));
        assert!(!event_affects_target(&changed, Path::new("dir/file.md")));
        assert!(event_affects_target(&removed, Path::new("dir/file.md")));
        assert!(event_affects_target(&removed, Path::new("dir")));
        assert!(!event_affects_target(
            &event("dir/file.md", FsEventKind::Changed),
            Path::new("other.md")
        ));
    }
}
