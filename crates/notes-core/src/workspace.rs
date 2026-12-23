//! Workspace storage: backend trait, local filesystem backend, and path-safe operations.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::error::{CoreError, Result};

/// Maximum size of a text file accepted by `read`.
pub const MAX_TEXT_FILE_BYTES: usize = 2 * 1024 * 1024;

/// Absolute upper bound for text files opened read-only via `read_large`.
pub const READ_HARD_LIMIT_BYTES: usize = 16 * 1024 * 1024;

/// Maximum size of a binary document read via `read_bytes`.
pub const MAX_BINARY_FILE_BYTES: usize = 50 * 1024 * 1024;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A directory entry returned by `list_dir`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
}

/// A single line match returned by `search`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub path: PathBuf,
    /// 1-based line number.
    pub line: usize,
    pub text: String,
}

/// Storage backend operating on paths relative to a workspace root.
pub trait WorkspaceBackend {
    fn list_dir(&self, path: &Path) -> Result<Vec<DirEntry>>;
    fn read(&self, path: &Path) -> Result<String>;
    /// Reads a text file up to `READ_HARD_LIMIT_BYTES` for read-only viewing.
    fn read_large(&self, path: &Path) -> Result<String>;
    /// Reads raw bytes for binary document formats (Office, etc.).
    fn read_bytes(&self, path: &Path) -> Result<Vec<u8>>;
    fn write(&self, path: &Path, content: &str) -> Result<()>;
    fn create_file(&self, path: &Path) -> Result<()>;
    fn create_dir(&self, path: &Path) -> Result<()>;
    fn rename(&self, from: &Path, to: &Path) -> Result<()>;
    fn delete(&self, path: &Path) -> Result<()>;
    /// Duplicates a file or directory in the same parent with a unique copy name.
    fn duplicate(&self, path: &Path) -> Result<PathBuf>;
    fn search(&self, query: &str) -> Result<Vec<SearchHit>> {
        self.search_cancellable(query, &AtomicBool::new(false))
    }
    /// Searches text files, polling `cancel` periodically. When cancelled,
    /// returns `Ok(Vec::new())` even if some matches were already found.
    fn search_cancellable(&self, query: &str, cancel: &AtomicBool) -> Result<Vec<SearchHit>>;
    /// Recursively lists workspace-relative file paths, skipping `.git` and
    /// `target` directories, sorted lexicographically.
    fn list_files(&self) -> Result<Vec<PathBuf>>;
}

/// Validates and normalizes a workspace-relative path.
///
/// Rejects absolute paths, Windows prefixes, root/prefix components, and any
/// `..` component (even if it would stay inside the workspace). CurDir (`.`)
/// components are dropped. An empty result represents the workspace root.
pub fn normalize_relative(path: &Path) -> Result<PathBuf> {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => normalized.push(part),
            Component::CurDir => {}
            Component::ParentDir => {
                return Err(CoreError::OutsideWorkspace(path.display().to_string()));
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(CoreError::OutsideWorkspace(path.display().to_string()));
            }
        }
    }
    Ok(normalized)
}

/// Requires a non-empty relative path.
fn normalize_non_empty(path: &Path) -> Result<PathBuf> {
    let normalized = normalize_relative(path)?;
    if normalized.as_os_str().is_empty() {
        return Err(CoreError::InvalidPath(path.display().to_string()));
    }
    Ok(normalized)
}

fn read_text_at(target: &Path, label: &Path, limit: usize) -> Result<String> {
    let metadata = fs::metadata(target).map_err(|err| CoreError::from_io(target, err))?;
    if metadata.is_dir() {
        return Err(CoreError::InvalidPath(label.display().to_string()));
    }
    if metadata.len() > limit as u64 {
        return Err(CoreError::TooLarge(label.display().to_string()));
    }
    let bytes = fs::read(target).map_err(|err| CoreError::from_io(target, err))?;
    if bytes.len() > limit {
        return Err(CoreError::TooLarge(label.display().to_string()));
    }
    if bytes.contains(&0) {
        return Err(CoreError::BinaryFile(label.display().to_string()));
    }
    String::from_utf8(bytes).map_err(|_| CoreError::BinaryFile(label.display().to_string()))
}

/// Reads a filesystem path as UTF-8 text with an explicit byte limit.
///
/// This is the shared implementation behind `Workspace::read` and
/// `Workspace::read_large`; it is public so callers and tests can exercise
/// custom limits without creating multi-megabyte files.
pub fn read_text_with_limit(path: &Path, limit: usize) -> Result<String> {
    read_text_at(path, path, limit)
}

fn read_bytes_at(target: &Path, label: &Path, limit: usize) -> Result<Vec<u8>> {
    let metadata = fs::metadata(target).map_err(|err| CoreError::from_io(target, err))?;
    if metadata.is_dir() {
        return Err(CoreError::InvalidPath(label.display().to_string()));
    }
    if metadata.len() > limit as u64 {
        return Err(CoreError::TooLarge(label.display().to_string()));
    }
    let bytes = fs::read(target).map_err(|err| CoreError::from_io(target, err))?;
    if bytes.len() > limit {
        return Err(CoreError::TooLarge(label.display().to_string()));
    }
    Ok(bytes)
}

/// Reads raw bytes from a filesystem path with an explicit size limit.
pub fn read_bytes_with_limit(path: &Path, limit: usize) -> Result<Vec<u8>> {
    read_bytes_at(path, path, limit)
}

const SNIFF_BYTES: usize = 8 * 1024;

const BINARY_EXTENSIONS: &[&str] = &[
    "zip", "exe", "dll", "so", "dylib", "bin", "o", "a", "class", "jar", "wasm", "7z", "rar", "gz",
    "bz2", "xz", "tar", "zst", "tgz", "tbz2", "txz", "cbz", "cbr", "png", "jpg", "jpeg", "gif",
    "webp", "bmp", "ico", "psd", "mp3", "mp4", "mkv", "mov", "avi", "wav", "flac", "ogg", "opus",
    "aac", "wma", "mid", "midi", "webm", "flv", "wmv", "mpg", "mpeg", "3gp", "sqlite", "db", "ttf",
    "otf", "ttc", "woff", "woff2", "eot", "odt", "ods", "odp", "epub", "iso", "dmg", "msi", "apk",
    "deb", "rpm", "doc", "xls", "ppt", "bat", "cmd", "com", "scr",
];

/// Returns whether a workspace file should be shown in the file tree/palette.
///
/// Directories are handled by callers. PDFs and Office documents are supported
/// explicitly despite being binary, and CSV is allowed explicitly so legacy
/// encodings such as Windows-1254 remain visible; known
/// binary/archive/executable extensions are rejected outright, and remaining
/// files are accepted only when their initial bytes look like UTF-8 text
/// without NUL bytes.
pub fn is_readable_file(path: &Path) -> bool {
    let metadata = match fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(_) => return false,
    };
    if !metadata.is_file() {
        return false;
    }
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase());
    if let Some(ext) = extension.as_deref() {
        if matches!(ext, "pdf" | "docx" | "xlsx" | "pptx" | "csv") {
            return true;
        }
        if BINARY_EXTENSIONS.contains(&ext) {
            return false;
        }
    }
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(_) => return false,
    };
    let mut buffer = [0u8; SNIFF_BYTES];
    let read = match file.read(&mut buffer) {
        Ok(read) => read,
        Err(_) => return false,
    };
    let chunk = &buffer[..read];
    if chunk.contains(&0) {
        return false;
    }
    match std::str::from_utf8(chunk) {
        Ok(_) => true,
        Err(err) => err.error_len().is_none(),
    }
}

/// `std::fs`-backed workspace backend.
#[derive(Debug)]
pub struct LocalFsBackend {
    root: PathBuf,
}

impl LocalFsBackend {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    fn read_with_limit(&self, path: &Path, limit: usize) -> Result<String> {
        let relative = normalize_non_empty(path)?;
        let target = self.root.join(&relative);
        read_text_at(&target, &relative, limit)
    }

    fn read_bytes_with_limit(&self, path: &Path, limit: usize) -> Result<Vec<u8>> {
        let relative = normalize_non_empty(path)?;
        let target = self.root.join(&relative);
        read_bytes_at(&target, &relative, limit)
    }

    fn resolve_non_empty(&self, path: &Path) -> Result<PathBuf> {
        let relative = normalize_non_empty(path)?;
        Ok(self.root.join(relative))
    }

    fn temp_path(dest: &Path) -> PathBuf {
        let parent = dest.parent().unwrap_or_else(|| Path::new("."));
        let file_name = dest
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "file".to_string());
        let pid = std::process::id();
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        parent.join(format!(".{file_name}.tmp.{pid}.{counter}"))
    }

    fn write_atomic(&self, dest: &Path, content: &str) -> Result<()> {
        let temp = Self::temp_path(dest);
        let write_result = (|| -> io::Result<()> {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)?;
            file.write_all(content.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&temp, dest)
        })();

        if let Err(err) = write_result {
            let _ = fs::remove_file(&temp);
            return Err(CoreError::from_io(dest, err));
        }
        Ok(())
    }

    fn duplicate_candidate(relative: &Path, is_dir: bool, counter: u32) -> PathBuf {
        let parent = relative.parent().unwrap_or_else(|| Path::new(""));
        if is_dir {
            let name = relative
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let suffix = if counter <= 1 {
                String::new()
            } else {
                format!(" {counter}")
            };
            return parent.join(format!("{name} copy{suffix}"));
        }
        let stem = relative
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default();
        let extension = relative
            .extension()
            .map(|ext| format!(".{}", ext.to_string_lossy()))
            .unwrap_or_default();
        let suffix = if counter <= 1 {
            String::new()
        } else {
            format!(" {counter}")
        };
        parent.join(format!("{stem} copy{suffix}{extension}"))
    }

    fn copy_dir_recursive(source: &Path, destination: &Path) -> Result<()> {
        let copy_result = (|| -> Result<()> {
            fs::create_dir_all(destination).map_err(|err| CoreError::from_io(destination, err))?;
            let entries = fs::read_dir(source).map_err(|err| CoreError::from_io(source, err))?;
            for entry in entries {
                let entry = entry.map_err(CoreError::Io)?;
                let file_type = entry.file_type().map_err(CoreError::Io)?;
                let source_child = entry.path();
                let destination_child = destination.join(entry.file_name());
                if file_type.is_dir() {
                    Self::copy_dir_recursive(&source_child, &destination_child)?;
                } else if file_type.is_file() {
                    fs::copy(&source_child, &destination_child)
                        .map_err(|err| CoreError::from_io(&source_child, err))?;
                }
            }
            Ok(())
        })();
        if copy_result.is_err() {
            let _ = fs::remove_dir_all(destination);
        }
        copy_result
    }

    fn skip_dir_name(name: &str) -> bool {
        name == ".git" || name == "target"
    }

    fn collect_search(
        &self,
        dir: &Path,
        relative_dir: &Path,
        needle: &str,
        cancel: &AtomicBool,
        hits: &mut Vec<SearchHit>,
    ) -> Result<()> {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(CoreError::from_io(dir, err)),
        };

        let mut children = Vec::new();
        for entry in entries {
            let entry = entry.map_err(CoreError::Io)?;
            children.push(entry);
        }
        children.sort_by_key(|entry| entry.file_name());

        for entry in children {
            if cancel.load(Ordering::Relaxed) {
                return Ok(());
            }
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(_) => continue,
            };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if file_type.is_dir() {
                if Self::skip_dir_name(&name) {
                    continue;
                }
                let child_relative = relative_dir.join(name.as_ref());
                self.collect_search(&entry.path(), &child_relative, needle, cancel, hits)?;
                if cancel.load(Ordering::Relaxed) {
                    return Ok(());
                }
            } else if file_type.is_file() {
                let path = entry.path();
                let metadata = match fs::metadata(&path) {
                    Ok(metadata) => metadata,
                    Err(_) => continue,
                };
                if metadata.len() as usize > MAX_TEXT_FILE_BYTES {
                    continue;
                }
                let bytes = match fs::read(&path) {
                    Ok(bytes) => bytes,
                    Err(_) => continue,
                };
                if bytes.contains(&0) {
                    continue;
                }
                let Ok(text) = String::from_utf8(bytes) else {
                    continue;
                };
                let relative_path = relative_dir.join(name.as_ref());
                for (index, line) in text.lines().enumerate() {
                    if cancel.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    if line.to_lowercase().contains(needle) {
                        hits.push(SearchHit {
                            path: relative_path.clone(),
                            line: index + 1,
                            text: line.to_string(),
                        });
                    }
                }
            }
        }
        Ok(())
    }

    fn collect_files(
        &self,
        dir: &Path,
        relative_dir: &Path,
        files: &mut Vec<PathBuf>,
    ) -> Result<()> {
        let entries = match fs::read_dir(dir) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(CoreError::from_io(dir, err)),
        };
        let mut children = Vec::new();
        for entry in entries.flatten() {
            children.push(entry);
        }
        children.sort_by_key(|entry| entry.file_name());
        for entry in children {
            let file_type = match entry.file_type() {
                Ok(file_type) => file_type,
                Err(_) => continue,
            };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if file_type.is_dir() {
                if Self::skip_dir_name(&name) {
                    continue;
                }
                let child_relative = relative_dir.join(name.as_ref());
                let _ = self.collect_files(&entry.path(), &child_relative, files);
            } else if file_type.is_file() && is_readable_file(&entry.path()) {
                files.push(relative_dir.join(name.as_ref()));
            }
        }
        Ok(())
    }
}

impl WorkspaceBackend for LocalFsBackend {
    fn list_dir(&self, path: &Path) -> Result<Vec<DirEntry>> {
        let relative = normalize_relative(path)?;
        let dir = self.root.join(&relative);
        let mut entries = Vec::new();
        for entry in fs::read_dir(&dir).map_err(|err| CoreError::from_io(&dir, err))? {
            let entry = entry.map_err(CoreError::Io)?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_dir = entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false);
            if !is_dir && !is_readable_file(&entry.path()) {
                continue;
            }
            entries.push(DirEntry {
                path: relative.join(&name),
                name,
                is_dir,
            });
        }
        entries.sort_by(|a, b| {
            b.is_dir
                .cmp(&a.is_dir)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.name.cmp(&b.name))
        });
        Ok(entries)
    }

    fn read(&self, path: &Path) -> Result<String> {
        self.read_with_limit(path, MAX_TEXT_FILE_BYTES)
    }

    fn read_large(&self, path: &Path) -> Result<String> {
        self.read_with_limit(path, READ_HARD_LIMIT_BYTES)
    }

    fn read_bytes(&self, path: &Path) -> Result<Vec<u8>> {
        self.read_bytes_with_limit(path, MAX_BINARY_FILE_BYTES)
    }

    fn write(&self, path: &Path, content: &str) -> Result<()> {
        let resolved = self.resolve_non_empty(path)?;
        self.write_atomic(&resolved, content)
    }

    fn create_file(&self, path: &Path) -> Result<()> {
        let target = self.resolve_non_empty(path)?;
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
            .map(|_| ())
            .map_err(|err| CoreError::from_io(&target, err))
    }

    fn create_dir(&self, path: &Path) -> Result<()> {
        let target = self.resolve_non_empty(path)?;
        fs::create_dir_all(&target).map_err(|err| CoreError::from_io(&target, err))
    }

    fn rename(&self, from: &Path, to: &Path) -> Result<()> {
        let from_target = self.resolve_non_empty(from)?;
        let to_target = self.resolve_non_empty(to)?;
        fs::rename(&from_target, &to_target).map_err(|err| CoreError::from_io(&from_target, err))
    }

    fn delete(&self, path: &Path) -> Result<()> {
        let target = self.resolve_non_empty(path)?;
        let metadata =
            fs::symlink_metadata(&target).map_err(|err| CoreError::from_io(&target, err))?;
        if metadata.is_dir() {
            fs::remove_dir_all(&target).map_err(|err| CoreError::from_io(&target, err))
        } else {
            fs::remove_file(&target).map_err(|err| CoreError::from_io(&target, err))
        }
    }

    fn duplicate(&self, path: &Path) -> Result<PathBuf> {
        let relative = normalize_non_empty(path)?;
        let source = self.root.join(&relative);
        let metadata = fs::metadata(&source).map_err(|err| CoreError::from_io(&source, err))?;
        let is_dir = metadata.is_dir();
        if !is_dir && !metadata.is_file() {
            return Err(CoreError::InvalidPath(relative.display().to_string()));
        }
        let mut counter = 1u32;
        let mut candidate = Self::duplicate_candidate(&relative, is_dir, counter);
        while self.root.join(&candidate).exists() {
            counter = counter.saturating_add(1);
            if counter > 10_000 {
                return Err(CoreError::AlreadyExists(candidate.display().to_string()));
            }
            candidate = Self::duplicate_candidate(&relative, is_dir, counter);
        }
        let destination = self.root.join(&candidate);
        if is_dir {
            Self::copy_dir_recursive(&source, &destination)?;
        } else {
            fs::copy(&source, &destination).map_err(|err| CoreError::from_io(&destination, err))?;
        }
        Ok(candidate)
    }

    fn search_cancellable(&self, query: &str, cancel: &AtomicBool) -> Result<Vec<SearchHit>> {
        if query.is_empty() || cancel.load(Ordering::Relaxed) {
            return Ok(Vec::new());
        }
        let needle = query.to_lowercase();
        let mut hits = Vec::new();
        self.collect_search(&self.root, Path::new(""), &needle, cancel, &mut hits)?;
        if cancel.load(Ordering::Relaxed) {
            return Ok(Vec::new());
        }
        hits.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.line.cmp(&b.line)));
        Ok(hits)
    }

    fn list_files(&self) -> Result<Vec<PathBuf>> {
        let mut files = Vec::new();
        self.collect_files(&self.root, Path::new(""), &mut files)?;
        files.sort();
        Ok(files)
    }
}

/// A workspace rooted at a directory with a pluggable storage backend.
pub struct Workspace {
    root: PathBuf,
    backend: Box<dyn WorkspaceBackend>,
}

impl Workspace {
    /// Opens a workspace rooted at `root` using the local filesystem backend.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let backend = LocalFsBackend::new(root.clone());
        Self {
            root,
            backend: Box::new(backend),
        }
    }

    /// Creates a workspace with a custom backend (for future sync/auth backends).
    pub fn with_backend(root: impl Into<PathBuf>, backend: Box<dyn WorkspaceBackend>) -> Self {
        Self {
            root: root.into(),
            backend,
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn list_dir(&self, path: &Path) -> Result<Vec<DirEntry>> {
        let relative = normalize_relative(path)?;
        self.backend.list_dir(&relative)
    }

    pub fn read(&self, path: &Path) -> Result<String> {
        let relative = normalize_non_empty(path)?;
        self.backend.read(&relative)
    }

    /// Reads a large text file for read-only viewing.
    ///
    /// Rejects binary files as `BinaryFile` and files over
    /// `READ_HARD_LIMIT_BYTES` as `TooLarge`.
    pub fn read_large(&self, path: &Path) -> Result<String> {
        let relative = normalize_non_empty(path)?;
        self.backend.read_large(&relative)
    }

    /// Reads raw bytes for binary document formats up to
    /// `MAX_BINARY_FILE_BYTES`.
    pub fn read_bytes(&self, path: &Path) -> Result<Vec<u8>> {
        let relative = normalize_non_empty(path)?;
        self.backend.read_bytes(&relative)
    }

    pub fn write(&self, path: &Path, content: &str) -> Result<()> {
        let relative = normalize_non_empty(path)?;
        self.backend.write(&relative, content)
    }

    pub fn create_file(&self, path: &Path) -> Result<()> {
        let relative = normalize_non_empty(path)?;
        self.backend.create_file(&relative)
    }

    pub fn create_dir(&self, path: &Path) -> Result<()> {
        let relative = normalize_non_empty(path)?;
        self.backend.create_dir(&relative)
    }

    pub fn rename(&self, from: &Path, to: &Path) -> Result<()> {
        let from_relative = normalize_non_empty(from)?;
        let to_relative = normalize_non_empty(to)?;
        self.backend.rename(&from_relative, &to_relative)
    }

    pub fn delete(&self, path: &Path) -> Result<()> {
        let relative = normalize_non_empty(path)?;
        self.backend.delete(&relative)
    }

    /// Duplicates a file or directory in the same parent with a unique copy name.
    pub fn duplicate(&self, path: &Path) -> Result<PathBuf> {
        let relative = normalize_non_empty(path)?;
        self.backend.duplicate(&relative)
    }

    pub fn search(&self, query: &str) -> Result<Vec<SearchHit>> {
        self.backend.search(query)
    }

    /// Searches text files, polling `cancel` periodically. Returns
    /// `Ok(Vec::new())` when cancelled.
    pub fn search_cancellable(&self, query: &str, cancel: &AtomicBool) -> Result<Vec<SearchHit>> {
        self.backend.search_cancellable(query, cancel)
    }

    /// Recursively lists workspace-relative file paths, sorted lexicographically,
    /// skipping `.git` and `target` directories.
    pub fn list_files(&self) -> Result<Vec<PathBuf>> {
        self.backend.list_files()
    }
}
