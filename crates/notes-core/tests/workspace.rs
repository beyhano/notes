use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use notes_core::{
    CoreError, MAX_TEXT_FILE_BYTES, Workspace, read_bytes_with_limit, read_text_with_limit,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempWorkspace {
    root: PathBuf,
    workspace: Workspace,
}

impl TempWorkspace {
    fn new(name: &str) -> Self {
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "notes-core-test-{name}-{}-{unique}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("create temp workspace root");
        let workspace = Workspace::new(root.clone());
        Self { root, workspace }
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn write_and_read_and_atomic_overwrite() {
    let ws = TempWorkspace::new("crud");
    ws.workspace.write(Path::new("note.md"), "hello\n").unwrap();
    assert_eq!(ws.workspace.read(Path::new("note.md")).unwrap(), "hello\n");

    ws.workspace
        .write(Path::new("note.md"), "updated world\n")
        .unwrap();
    assert_eq!(
        ws.workspace.read(Path::new("note.md")).unwrap(),
        "updated world\n"
    );

    // No temporary files remain after atomic writes.
    let names: Vec<String> = fs::read_dir(&ws.root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["note.md".to_string()]);
}

#[test]
fn write_failure_cleans_up_temp_file() {
    let ws = TempWorkspace::new("write-fail");
    // Destination directory does not exist, so opening the temp file fails.
    let result = ws.workspace.write(Path::new("missing/note.md"), "data");
    assert!(result.is_err());
    assert!(fs::read_dir(&ws.root).unwrap().next().is_none());
}

#[test]
fn create_file_and_duplicate_rejection() {
    let ws = TempWorkspace::new("create");
    ws.workspace.create_file(Path::new("a.txt")).unwrap();
    assert_eq!(ws.workspace.read(Path::new("a.txt")).unwrap(), "");
    let err = ws.workspace.create_file(Path::new("a.txt")).unwrap_err();
    assert!(matches!(err, CoreError::AlreadyExists(_)));
}

#[test]
fn create_dir_and_list_dir_sorting() {
    let ws = TempWorkspace::new("list");
    ws.workspace.create_dir(Path::new("zeta")).unwrap();
    ws.workspace.create_dir(Path::new("Alpha")).unwrap();
    ws.workspace.create_file(Path::new("b.txt")).unwrap();
    ws.workspace.create_file(Path::new("A.txt")).unwrap();

    let entries = ws.workspace.list_dir(Path::new("")).unwrap();
    let summary: Vec<(String, bool)> = entries
        .iter()
        .map(|entry| (entry.name.clone(), entry.is_dir))
        .collect();
    assert_eq!(
        summary,
        vec![
            ("Alpha".to_string(), true),
            ("zeta".to_string(), true),
            ("A.txt".to_string(), false),
            ("b.txt".to_string(), false),
        ]
    );
    assert_eq!(entries[0].path, PathBuf::from("Alpha"));

    let nested = ws.workspace.list_dir(Path::new("Alpha")).unwrap();
    assert!(nested.is_empty());
}

#[test]
fn rename_and_delete() {
    let ws = TempWorkspace::new("rename-delete");
    ws.workspace.write(Path::new("old.txt"), "content").unwrap();
    ws.workspace
        .rename(Path::new("old.txt"), Path::new("new.txt"))
        .unwrap();
    assert!(matches!(
        ws.workspace.read(Path::new("old.txt")),
        Err(CoreError::NotFound(_))
    ));
    assert_eq!(ws.workspace.read(Path::new("new.txt")).unwrap(), "content");

    ws.workspace.delete(Path::new("new.txt")).unwrap();
    assert!(matches!(
        ws.workspace.read(Path::new("new.txt")),
        Err(CoreError::NotFound(_))
    ));

    ws.workspace.create_dir(Path::new("dir/sub")).unwrap();
    ws.workspace
        .write(Path::new("dir/sub/file.md"), "x")
        .unwrap();
    ws.workspace.delete(Path::new("dir")).unwrap();
    assert!(!ws.root.join("dir").exists());
}

#[test]
fn traversal_and_absolute_paths_are_rejected() {
    let ws = TempWorkspace::new("traversal");
    let outside = ws.root.parent().unwrap().join("notes-outside.txt");

    let bad_paths = [
        Path::new("../x"),
        Path::new("/etc/passwd"),
        Path::new("a/../../x"),
        Path::new("a/../b"),
        Path::new(".."),
    ];

    for path in bad_paths {
        assert!(
            matches!(ws.workspace.read(path), Err(CoreError::OutsideWorkspace(_))),
            "read should reject {path:?}"
        );
        assert!(
            matches!(
                ws.workspace.write(path, "bad"),
                Err(CoreError::OutsideWorkspace(_))
            ),
            "write should reject {path:?}"
        );
        assert!(
            matches!(
                ws.workspace.create_file(path),
                Err(CoreError::OutsideWorkspace(_))
            ),
            "create_file should reject {path:?}"
        );
        assert!(
            matches!(
                ws.workspace.rename(Path::new("ok.txt"), path),
                Err(CoreError::OutsideWorkspace(_))
            ),
            "rename should reject {path:?}"
        );
        assert!(
            matches!(
                ws.workspace.delete(path),
                Err(CoreError::OutsideWorkspace(_))
            ),
            "delete should reject {path:?}"
        );
    }

    assert!(!outside.exists());
    assert!(!ws.root.join("x").exists());
}

#[test]
fn empty_path_rejected_for_file_operations() {
    let ws = TempWorkspace::new("empty");
    assert!(matches!(
        ws.workspace.read(Path::new("")),
        Err(CoreError::InvalidPath(_))
    ));
    assert!(matches!(
        ws.workspace.write(Path::new("."), "x"),
        Err(CoreError::InvalidPath(_))
    ));
}

#[test]
fn search_finds_lines_and_skips_ignored_and_binary() {
    let ws = TempWorkspace::new("search");
    ws.workspace.create_dir(Path::new("sub")).unwrap();
    ws.workspace
        .write(Path::new("a.txt"), "First line\nNeedle here\nlast\n")
        .unwrap();
    ws.workspace
        .write(Path::new("sub/b.md"), "no match\nNEEDLE uppercase\n")
        .unwrap();
    ws.workspace.create_dir(Path::new(".git")).unwrap();
    ws.workspace
        .write(Path::new(".git/secret.txt"), "needle in git\n")
        .unwrap();
    ws.workspace.create_dir(Path::new("target")).unwrap();
    ws.workspace
        .write(Path::new("target/build.txt"), "needle in target\n")
        .unwrap();
    fs::write(ws.root.join("blob.bin"), b"needle\0binary").unwrap();

    let hits = ws.workspace.search("needle").unwrap();
    let summary: Vec<(PathBuf, usize, String)> = hits
        .into_iter()
        .map(|hit| (hit.path, hit.line, hit.text))
        .collect();
    assert_eq!(
        summary,
        vec![
            (PathBuf::from("a.txt"), 2, "Needle here".to_string()),
            (PathBuf::from("sub/b.md"), 2, "NEEDLE uppercase".to_string()),
        ]
    );

    assert!(ws.workspace.search("").unwrap().is_empty());
}

#[test]
fn read_rejects_binary_and_missing() {
    let ws = TempWorkspace::new("binary");
    fs::write(ws.root.join("bin.dat"), b"abc\0def").unwrap();
    assert!(matches!(
        ws.workspace.read(Path::new("bin.dat")),
        Err(CoreError::BinaryFile(_))
    ));
    assert!(matches!(
        ws.workspace.read(Path::new("nope.txt")),
        Err(CoreError::NotFound(_))
    ));
    assert!(matches!(
        ws.workspace.list_dir(Path::new("nope")),
        Err(CoreError::NotFound(_))
    ));
}

#[test]
fn search_cancellable_returns_empty_when_cancelled() {
    let ws = TempWorkspace::new("cancel");
    ws.workspace
        .write(Path::new("a.txt"), "needle here\n")
        .unwrap();
    ws.workspace.create_dir(Path::new("sub")).unwrap();
    ws.workspace
        .write(Path::new("sub/b.txt"), "needle there\n")
        .unwrap();

    let cancel = AtomicBool::new(true);
    assert!(
        ws.workspace
            .search_cancellable("needle", &cancel)
            .unwrap()
            .is_empty()
    );

    let cancel = AtomicBool::new(false);
    let hits = ws.workspace.search_cancellable("needle", &cancel).unwrap();
    assert_eq!(hits.len(), 2);
}

#[test]
fn list_files_is_recursive_sorted_and_skips_ignored_dirs() {
    let ws = TempWorkspace::new("list-files");
    ws.workspace.create_file(Path::new("b.txt")).unwrap();
    ws.workspace.create_file(Path::new("a.txt")).unwrap();
    ws.workspace.create_dir(Path::new("dir/sub")).unwrap();
    ws.workspace
        .write(Path::new("dir/sub/note.md"), "x")
        .unwrap();
    ws.workspace.create_dir(Path::new("dir/.git")).unwrap();
    ws.workspace
        .write(Path::new("dir/.git/secret.txt"), "x")
        .unwrap();
    ws.workspace.create_dir(Path::new("dir/target")).unwrap();
    ws.workspace
        .write(Path::new("dir/target/out.txt"), "x")
        .unwrap();
    fs::write(ws.root.join("blob.bin"), b"bytes").unwrap();

    let files = ws.workspace.list_files().unwrap();
    assert_eq!(
        files,
        vec![
            PathBuf::from("a.txt"),
            PathBuf::from("b.txt"),
            PathBuf::from("dir").join("sub").join("note.md"),
        ]
    );

    let empty = TempWorkspace::new("list-files-empty");
    let empty_files = empty.workspace.list_files().unwrap();
    assert!(empty_files.is_empty());
}

#[test]
fn large_text_file_reads_via_read_large_only() {
    let ws = TempWorkspace::new("large");
    let content = "x".repeat(MAX_TEXT_FILE_BYTES + 1024);
    fs::write(ws.root.join("big.txt"), &content).unwrap();

    assert!(matches!(
        ws.workspace.read(Path::new("big.txt")),
        Err(CoreError::TooLarge(_))
    ));
    let large = ws.workspace.read_large(Path::new("big.txt")).unwrap();
    assert_eq!(large.len(), content.len());
    assert_eq!(large, content);

    let mut binary = vec![b'a'; MAX_TEXT_FILE_BYTES + 10];
    binary[0] = 0;
    fs::write(ws.root.join("binary.dat"), binary).unwrap();
    assert!(matches!(
        ws.workspace.read_large(Path::new("binary.dat")),
        Err(CoreError::BinaryFile(_))
    ));
}

#[test]
fn read_text_with_limit_honors_custom_limit_and_binary_check() {
    let ws = TempWorkspace::new("limit-helper");
    let path = ws.root.join("sample.txt");
    fs::write(&path, "abcdef").unwrap();

    assert_eq!(read_text_with_limit(&path, 6).unwrap(), "abcdef");
    assert!(matches!(
        read_text_with_limit(&path, 5),
        Err(CoreError::TooLarge(_))
    ));

    let binary = ws.root.join("sample.bin");
    fs::write(&binary, b"ab\0cd").unwrap();
    assert!(matches!(
        read_text_with_limit(&binary, 100),
        Err(CoreError::BinaryFile(_))
    ));

    let invalid = ws.root.join("invalid.txt");
    fs::write(&invalid, [0xff, 0xfe, 0xfd]).unwrap();
    assert!(matches!(
        read_text_with_limit(&invalid, 100),
        Err(CoreError::BinaryFile(_))
    ));
}

#[test]
fn list_dir_and_list_files_only_include_readable_files() {
    let ws = TempWorkspace::new("readable-filter");
    ws.workspace.write(Path::new("note.md"), "# note").unwrap();
    ws.workspace
        .write(Path::new("page.html"), "<h1>page</h1>")
        .unwrap();
    ws.workspace.create_dir(Path::new("sub")).unwrap();
    ws.workspace
        .write(Path::new("sub/child.md"), "child")
        .unwrap();
    fs::write(ws.root.join("doc.pdf"), b"%PDF-1.4\n\0binary").unwrap();
    fs::write(ws.root.join("word.docx"), b"PK\x03\x04\0docx").unwrap();
    fs::write(ws.root.join("sheet.xlsx"), b"PK\x03\x04\0xlsx").unwrap();
    fs::write(ws.root.join("slides.pptx"), b"PK\x03\x04\0pptx").unwrap();
    fs::write(ws.root.join("data.csv"), [0xF0, b';', 0xFE, b'\n']).unwrap();
    fs::write(ws.root.join("archive.zip"), b"PK\x03\x04\0binary").unwrap();
    fs::write(ws.root.join("prog.exe"), b"MZ\0binary").unwrap();
    fs::write(
        ws.root.join("data.bin"),
        b"plain text in a binary extension",
    )
    .unwrap();
    fs::write(
        ws.root.join("image.png"),
        b"\x89PNG\r\n\x1a\n\0\0\0\rbinary",
    )
    .unwrap();
    fs::write(ws.root.join("fake.txt"), b"text\0binary").unwrap();
    fs::write(ws.root.join("README"), b"extensionless text").unwrap();
    fs::write(ws.root.join("empty"), b"").unwrap();

    let entries = ws.workspace.list_dir(Path::new("")).unwrap();
    let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
    for expected in [
        "sub",
        "note.md",
        "page.html",
        "doc.pdf",
        "word.docx",
        "sheet.xlsx",
        "slides.pptx",
        "data.csv",
        "README",
        "empty",
    ] {
        assert!(names.contains(&expected), "missing {expected} in {names:?}");
    }
    for hidden in [
        "archive.zip",
        "prog.exe",
        "data.bin",
        "image.png",
        "fake.txt",
    ] {
        assert!(!names.contains(&hidden), "unexpected {hidden} in {names:?}");
    }
    let sub = entries.iter().find(|entry| entry.name == "sub").unwrap();
    assert!(sub.is_dir);

    let files = ws.workspace.list_files().unwrap();
    assert_eq!(
        files,
        vec![
            PathBuf::from("README"),
            PathBuf::from("data.csv"),
            PathBuf::from("doc.pdf"),
            PathBuf::from("empty"),
            PathBuf::from("note.md"),
            PathBuf::from("page.html"),
            PathBuf::from("sheet.xlsx"),
            PathBuf::from("slides.pptx"),
            PathBuf::from("sub").join("child.md"),
            PathBuf::from("word.docx"),
        ]
    );
}

#[test]
fn duplicate_file_and_collision_numbering() {
    let ws = TempWorkspace::new("duplicate-file");
    ws.workspace.write(Path::new("note.md"), "hello").unwrap();

    let first = ws.workspace.duplicate(Path::new("note.md")).unwrap();
    assert_eq!(first, PathBuf::from("note copy.md"));
    assert_eq!(
        ws.workspace.read(Path::new("note copy.md")).unwrap(),
        "hello"
    );

    let second = ws.workspace.duplicate(Path::new("note.md")).unwrap();
    assert_eq!(second, PathBuf::from("note copy 2.md"));
    assert_eq!(
        ws.workspace.read(Path::new("note copy 2.md")).unwrap(),
        "hello"
    );

    ws.workspace.create_dir(Path::new("nested")).unwrap();
    // Binary files can also be duplicated with fs::copy.
    fs::write(ws.root.join("nested/data.bin"), [0u8, 1, 2, 255]).unwrap();
    let copied = ws
        .workspace
        .duplicate(Path::new("nested/data.bin"))
        .unwrap();
    assert_eq!(copied, PathBuf::from("nested/data copy.bin"));
    assert_eq!(
        fs::read(ws.root.join("nested/data copy.bin")).unwrap(),
        [0u8, 1, 2, 255]
    );
}

#[test]
fn duplicate_directory_is_recursive() {
    let ws = TempWorkspace::new("duplicate-dir");
    ws.workspace.create_dir(Path::new("docs/sub")).unwrap();
    ws.workspace.write(Path::new("docs/a.md"), "A").unwrap();
    ws.workspace
        .write(Path::new("docs/sub/b.txt"), "B")
        .unwrap();

    let copy = ws.workspace.duplicate(Path::new("docs")).unwrap();
    assert_eq!(copy, PathBuf::from("docs copy"));
    assert_eq!(ws.workspace.read(Path::new("docs copy/a.md")).unwrap(), "A");
    assert_eq!(
        ws.workspace.read(Path::new("docs copy/sub/b.txt")).unwrap(),
        "B"
    );

    let copy2 = ws.workspace.duplicate(Path::new("docs")).unwrap();
    assert_eq!(copy2, PathBuf::from("docs copy 2"));
    assert!(ws.root.join("docs copy 2/sub/b.txt").is_file());
}

#[test]
fn duplicate_rejects_missing_root_and_outside_paths() {
    let ws = TempWorkspace::new("duplicate-errors");
    assert!(matches!(
        ws.workspace.duplicate(Path::new("missing.md")),
        Err(CoreError::NotFound(_))
    ));
    assert!(matches!(
        ws.workspace.duplicate(Path::new("")),
        Err(CoreError::InvalidPath(_))
    ));
    assert!(matches!(
        ws.workspace.duplicate(Path::new(".")),
        Err(CoreError::InvalidPath(_))
    ));
    assert!(matches!(
        ws.workspace.duplicate(Path::new("../outside.txt")),
        Err(CoreError::OutsideWorkspace(_))
    ));
    assert!(matches!(
        ws.workspace.duplicate(Path::new("/absolute.txt")),
        Err(CoreError::OutsideWorkspace(_))
    ));
}

#[test]
fn read_bytes_reads_raw_files_and_enforces_limits() {
    let ws = TempWorkspace::new("read-bytes");
    let bytes = [0u8, 1, 2, 255, 10];
    fs::write(ws.root.join("blob.bin"), bytes).unwrap();
    assert_eq!(
        ws.workspace.read_bytes(Path::new("blob.bin")).unwrap(),
        bytes
    );
    assert!(matches!(
        ws.workspace.read_bytes(Path::new("missing.bin")),
        Err(CoreError::NotFound(_))
    ));
    ws.workspace.create_dir(Path::new("dir")).unwrap();
    assert!(matches!(
        ws.workspace.read_bytes(Path::new("dir")),
        Err(CoreError::InvalidPath(_))
    ));
    assert!(matches!(
        ws.workspace.read_bytes(Path::new("../outside.bin")),
        Err(CoreError::OutsideWorkspace(_))
    ));

    let path = ws.root.join("blob.bin");
    assert_eq!(read_bytes_with_limit(&path, 5).unwrap(), bytes);
    assert!(matches!(
        read_bytes_with_limit(&path, 4),
        Err(CoreError::TooLarge(_))
    ));
}
