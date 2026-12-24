//! UI language definitions and translations (English, Turkish, German).

/// Supported UI languages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Language {
    English,
    Turkish,
    German,
}

impl Language {
    pub const fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Turkish => "tr",
            Self::German => "de",
        }
    }

    pub fn from_code(code: &str) -> Option<Self> {
        match code.trim().to_ascii_lowercase().as_str() {
            "en" => Some(Self::English),
            "tr" => Some(Self::Turkish),
            "de" => Some(Self::German),
            _ => None,
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::Turkish => "Türkçe",
            Self::German => "Deutsch",
        }
    }

    pub const fn next(self) -> Self {
        match self {
            Self::English => Self::Turkish,
            Self::Turkish => Self::German,
            Self::German => Self::English,
        }
    }
}

/// Every user-facing UI string in the application.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TextKey {
    AppTitle,
    WelcomeTagline,
    OpenFolder,
    ToggleTheme,
    ToggleSidebar,
    TogglePreview,
    OpenFolderFirst,
    OpenFolderToBrowse,
    OpenFolderToSearch,
    OpenFolderBeforeOpening,
    NoFolderOpen,
    NoFolderIsOpen,
    StatusLink,
    StatusOpened,
    StatusLastFolderNotFound,
    StatusTheme,
    ThemeLight,
    ThemeDark,
    SidebarOn,
    SidebarOff,
    PreviewOn,
    PreviewOff,
    StatusHints,
    StatusError,
    StatusNoFileOpen,
    NoFileIsOpen,
    CannotEdit,
    SavedFile,
    CouldNotSave,
    FileIsReadOnly,
    FileNoLongerExists,
    ClosedWithoutSaving,
    SavedAndClosedOne,
    SavedAndClosedMany,
    ClosedOneWithoutSaving,
    ClosedManyWithoutSaving,
    ClosedOne,
    ClosedMany,
    PreviewShown,
    PreviewHidden,
    CouldNotSaveConfig,
    ConfigDirUnavailable,
    CouldNotOpenFolderPicker,
    FolderPickerClosed,
    CouldNotListFiles,
    OpenedReadOnly,
    CouldNotParseFile,
    SearchFailed,
    FileNotText,
    FileTooLarge,
    FileOutsideWorkspace,
    CouldNotOpen,
    PdfPreviewRequires,
    PdfCouldNotLoad,
    Search,
    SearchTypeToSearch,
    Searching,
    NoResults,
    OneResult,
    NResults,
    Open,
    Toggle,
    NewFile,
    NewFolder,
    Rename,
    Duplicate,
    CopyPath,
    CopyName,
    CopyPaths,
    Refresh,
    RevealInFileManager,
    Delete,
    DeleteNItems,
    Close,
    CloseOthers,
    CloseAll,
    Cut,
    Copy,
    Paste,
    SelectAll,
    TreeEmpty,
    SelectSingleToRename,
    SelectToRename,
    CannotRenameRoot,
    SelectToDelete,
    CannotDeleteRoot,
    NameCannotBeEmpty,
    Created,
    CouldNotCreate,
    CreatedFolder,
    CouldNotCreateFolder,
    RenamedTo,
    CouldNotRename,
    CouldNotDelete,
    DeletedOneItem,
    DeletedItem,
    DeletedNItems,
    DuplicatedAs,
    DuplicatedNItems,
    CouldNotDuplicate,
    CopiedPath,
    CopiedName,
    CopiedPaths,
    Refreshed,
    Revealed,
    CouldNotReveal,
    CouldNotBuildReveal,
    CouldNotReadFolder,
    CouldNotRefreshFolder,
    CouldNotOpenFolderItem,
    PaletteGoTo,
    NoMatches,
    PaletteCommandDetail,
    CommandSetLanguage,
    StatusLanguage,
    NewFileRootMsg,
    NewFileInMsg,
    NewFolderRootMsg,
    NewFolderInMsg,
    RenameMsg,
    DeleteItemConfirm,
    DeleteNSelectedConfirm,
    UnsavedChangesTitle,
    UnsavedCloseMsg,
    UnsavedBulkOneMsg,
    UnsavedBulkManyMsg,
    UnsavedQuitMsg,
    Cancel,
    Create,
    Save,
    DontSave,
    DiscardAll,
    SaveAll,
    FormatBold,
    FormatItalic,
    FormatStrikethrough,
    FormatInlineCode,
    FormatHeading1,
    FormatHeading2,
    FormatHeading3,
    FormatBulletList,
    FormatNumberedList,
    FormatTaskList,
    FormatQuote,
    FormatCodeBlock,
    FormatLink,
    ToolbarBold,
    ToolbarItalic,
    ToolbarStrikethrough,
    ToolbarInlineCode,
    FileKindMarkdown,
    FileKindHtml,
    FileKindPdf,
    FileKindPlain,
    FileKindDocx,
    FileKindXlsx,
    FileKindPptx,
    FileKindCsv,
    PreviewError,
    NothingToPreview,
    PreviewPlaceholder,
    PreviewImageFallback,
    PreviewImageAltFallback,
    PdfDpiLabel,
    PdfStatusPage,
    PdfPageLabel,
    PdfPageEmpty,
    PdfPrev,
    PdfNext,
    PdfCouldNotDisplay,
    PdfLoadingPage,
    PdfLoading,
    PdfNoPdfOpen,
    PdfCouldNotDisplayRendered,
    PdfNoPageRendered,
    StatusCursorSuffix,
    StatusReadOnlySuffix,
    StatusModifiedSuffix,
    PlaceholderEditorUnavailable,
    PlaceholderHtmlUnavailable,
    PlaceholderPdfUnavailable,
    PlaceholderOfficeUnavailable,
    PdfRotateLeft,
    PdfRotateRight,
    PdfMoveUp,
    PdfMoveDown,
    PdfInsertBlank,
    PdfDeletePage,
    PdfMerge,
    PdfToolSelect,
    PdfToolBox,
    PdfToolHighlight,
    PdfToolInk,
    PdfToolNote,
    PdfToolText,
    PdfStatusRotated,
    PdfStatusMoved,
    PdfStatusInserted,
    PdfStatusDeleted,
    PdfStatusMerged,
    PdfStatusAnnotationAdded,
    PdfStatusNoteAdded,
    PdfStatusTextAdded,
    PdfStatusTextMoved,
    PdfStatusTextRemoved,
    PdfDeleteText,
    PdfEditFailed,
    PdfMergeToolMissing,
    PdfDeleteConfirmTitle,
    PdfDeleteConfirmMsg,
    PdfNoteTitle,
    PdfNotePrompt,
    PdfTextTitle,
    PdfTextPrompt,
    AddButton,
    StatusReloadedFromDisk,
    FileChangedConflict,
    FileRemovedOnDisk,
    FileReloadFailed,
    FileWatcherUnavailable,
    PdfMergePickerFailed,
    PdfMergePickerClosed,
    ExportPdf,
    ExportDocx,
    ExportPptx,
    ExportXlsx,
    ExportCsv,
    CommandExportActivePdf,
    CommandExportActiveDocx,
    CommandExportActivePptx,
    CommandExportActiveXlsx,
    CommandExportActiveCsv,
    ExportedTo,
    ExportFailed,
    ExportUnsupported,
    ExportDocxFailed,
    ExportDocxUnsupported,
    ExportPptxFailed,
    ExportPptxUnsupported,
    ExportXlsxFailed,
    ExportXlsxUnsupported,
    ExportCsvFailed,
    ExportCsvUnsupported,
    CommandSyncConfigure,
    CommandSyncNow,
    CommandSyncStatus,
    SyncConfigureTitle,
    SyncConfigureMessage,
    SyncRemoteEmpty,
    SyncRemoteHasCredentials,
    SyncConfiguring,
    SyncRemoteConfigured,
    SyncConfigureFailed,
    SyncNotConfigured,
    SyncComplete,
    SyncNothingToSync,
    SyncFailed,
    SyncStatusNotRepo,
    SyncStatusNotConfigured,
    SyncStatusFailed,
    SyncStatusSummary,
    SyncRepoLabel,
    SyncDirtyYes,
    SyncDirtyNo,
    CommandCheckForUpdates,
    CommandInstallUpdate,
    StatusCheckingForUpdates,
    StatusUpdateUpToDate,
    StatusUpdateAvailable,
    StatusUpdateCheckFailed,
    StatusUpdateDownloading,
    StatusUpdateInstalledRestart,
    StatusUpdateDownloadedTo,
    StatusUpdateInstallerStarted,
    StatusUpdateInstallFailed,
    StatusNoUpdateToInstall,
}

/// Returns the translated string for `key` in `lang`.
pub fn tr(lang: Language, key: TextKey) -> &'static str {
    match key {
        TextKey::AppTitle => match lang {
            Language::English => "Notes",
            Language::Turkish => "Notlar",
            Language::German => "Notizen",
        },
        TextKey::WelcomeTagline => match lang {
            Language::English => "Open a folder to browse and edit your notes.",
            Language::Turkish => "Notlarınıza göz atmak ve düzenlemek için bir klasör açın.",
            Language::German => {
                "Öffnen Sie einen Ordner, um Ihre Notizen zu durchsuchen und zu bearbeiten."
            }
        },
        TextKey::OpenFolder => match lang {
            Language::English => "Open Folder",
            Language::Turkish => "Klasör Aç",
            Language::German => "Ordner öffnen",
        },
        TextKey::ToggleTheme => match lang {
            Language::English => "Toggle Theme",
            Language::Turkish => "Temayı Değiştir",
            Language::German => "Design umschalten",
        },
        TextKey::ToggleSidebar => match lang {
            Language::English => "Toggle Sidebar",
            Language::Turkish => "Kenar Çubuğunu Aç/Kapat",
            Language::German => "Seitenleiste umschalten",
        },
        TextKey::TogglePreview => match lang {
            Language::English => "Toggle Preview",
            Language::Turkish => "Önizlemeyi Aç/Kapat",
            Language::German => "Vorschau umschalten",
        },
        TextKey::OpenFolderFirst => match lang {
            Language::English => "Open a folder first",
            Language::Turkish => "Önce bir klasör açın",
            Language::German => "Öffnen Sie zuerst einen Ordner",
        },
        TextKey::OpenFolderToBrowse => match lang {
            Language::English => "Open a folder to browse files",
            Language::Turkish => "Dosyalara göz atmak için bir klasör açın",
            Language::German => "Öffnen Sie einen Ordner, um Dateien zu durchsuchen",
        },
        TextKey::OpenFolderToSearch => match lang {
            Language::English => "Open a folder to search",
            Language::Turkish => "Aramak için bir klasör açın",
            Language::German => "Öffnen Sie einen Ordner zum Suchen",
        },
        TextKey::OpenFolderBeforeOpening => match lang {
            Language::English => "Open a folder before opening files",
            Language::Turkish => "Dosyaları açmadan önce bir klasör açın",
            Language::German => "Öffnen Sie einen Ordner, bevor Sie Dateien öffnen",
        },
        TextKey::NoFolderOpen => match lang {
            Language::English => "No folder open",
            Language::Turkish => "Klasör açık değil",
            Language::German => "Kein Ordner geöffnet",
        },
        TextKey::NoFolderIsOpen => match lang {
            Language::English => "No folder is open",
            Language::Turkish => "Açık klasör yok",
            Language::German => "Es ist kein Ordner geöffnet",
        },
        TextKey::StatusLink => match lang {
            Language::English => "Link: {0}",
            Language::Turkish => "Bağlantı: {0}",
            Language::German => "Link: {0}",
        },
        TextKey::StatusOpened => match lang {
            Language::English => "Opened {0}",
            Language::Turkish => "{0} açıldı",
            Language::German => "{0} geöffnet",
        },
        TextKey::StatusLastFolderNotFound => match lang {
            Language::English => "Last folder not found: {0}",
            Language::Turkish => "Son klasör bulunamadı: {0}",
            Language::German => "Letzter Ordner nicht gefunden: {0}",
        },
        TextKey::StatusTheme => match lang {
            Language::English => "Theme: {0}",
            Language::Turkish => "Tema: {0}",
            Language::German => "Design: {0}",
        },
        TextKey::ThemeLight => match lang {
            Language::English => "Light",
            Language::Turkish => "Açık",
            Language::German => "Hell",
        },
        TextKey::ThemeDark => match lang {
            Language::English => "Dark",
            Language::Turkish => "Koyu",
            Language::German => "Dunkel",
        },
        TextKey::SidebarOn => match lang {
            Language::English => "Sidebar on",
            Language::Turkish => "Kenar çubuğu açık",
            Language::German => "Seitenleiste an",
        },
        TextKey::SidebarOff => match lang {
            Language::English => "Sidebar off",
            Language::Turkish => "Kenar çubuğu kapalı",
            Language::German => "Seitenleiste aus",
        },
        TextKey::PreviewOn => match lang {
            Language::English => "Preview on",
            Language::Turkish => "Önizleme açık",
            Language::German => "Vorschau an",
        },
        TextKey::PreviewOff => match lang {
            Language::English => "Preview off",
            Language::Turkish => "Önizleme kapalı",
            Language::German => "Vorschau aus",
        },
        TextKey::StatusHints => match lang {
            Language::English => "{0}B {1} · {0}E {2}",
            Language::Turkish => "{0}B {1} · {0}E {2}",
            Language::German => "{0}B {1} · {0}E {2}",
        },
        TextKey::StatusError => match lang {
            Language::English => "Error: {0}",
            Language::Turkish => "Hata: {0}",
            Language::German => "Fehler: {0}",
        },
        TextKey::StatusNoFileOpen => match lang {
            Language::English => "No file open — choose a file from the sidebar.",
            Language::Turkish => "Açık dosya yok — kenar çubuğundan bir dosya seçin.",
            Language::German => {
                "Keine Datei geöffnet — wählen Sie eine Datei aus der Seitenleiste."
            }
        },
        TextKey::NoFileIsOpen => match lang {
            Language::English => "No file is open",
            Language::Turkish => "Açık dosya yok",
            Language::German => "Es ist keine Datei geöffnet",
        },
        TextKey::CannotEdit => match lang {
            Language::English => "{0} cannot be edited",
            Language::Turkish => "{0} düzenlenemez",
            Language::German => "{0} kann nicht bearbeitet werden",
        },
        TextKey::SavedFile => match lang {
            Language::English => "Saved {0}",
            Language::Turkish => "{0} kaydedildi",
            Language::German => "{0} gespeichert",
        },
        TextKey::CouldNotSave => match lang {
            Language::English => "Could not save {0}: {1}",
            Language::Turkish => "{0} kaydedilemedi: {1}",
            Language::German => "{0} konnte nicht gespeichert werden: {1}",
        },
        TextKey::FileIsReadOnly => match lang {
            Language::English => "File is read-only",
            Language::Turkish => "Dosya salt okunur",
            Language::German => "Die Datei ist schreibgeschützt",
        },
        TextKey::FileNoLongerExists => match lang {
            Language::English => "File no longer exists: {0}",
            Language::Turkish => "Dosya artık mevcut değil: {0}",
            Language::German => "Die Datei existiert nicht mehr: {0}",
        },
        TextKey::ClosedWithoutSaving => match lang {
            Language::English => "Closed {0} without saving",
            Language::Turkish => "{0} kaydedilmeden kapatıldı",
            Language::German => "{0} wurde ohne Speichern geschlossen",
        },
        TextKey::SavedAndClosedOne => match lang {
            Language::English => "Saved and closed 1 tab",
            Language::Turkish => "1 sekme kaydedilip kapatıldı",
            Language::German => "1 Tab gespeichert und geschlossen",
        },
        TextKey::SavedAndClosedMany => match lang {
            Language::English => "Saved and closed {0} tabs",
            Language::Turkish => "{0} sekme kaydedilip kapatıldı",
            Language::German => "{0} Tabs gespeichert und geschlossen",
        },
        TextKey::ClosedOneWithoutSaving => match lang {
            Language::English => "Closed 1 tab without saving",
            Language::Turkish => "1 sekme kaydedilmeden kapatıldı",
            Language::German => "1 Tab ohne Speichern geschlossen",
        },
        TextKey::ClosedManyWithoutSaving => match lang {
            Language::English => "Closed {0} tabs without saving",
            Language::Turkish => "{0} sekme kaydedilmeden kapatıldı",
            Language::German => "{0} Tabs ohne Speichern geschlossen",
        },
        TextKey::ClosedOne => match lang {
            Language::English => "Closed 1 tab",
            Language::Turkish => "1 sekme kapatıldı",
            Language::German => "1 Tab geschlossen",
        },
        TextKey::ClosedMany => match lang {
            Language::English => "Closed {0} tabs",
            Language::Turkish => "{0} sekme kapatıldı",
            Language::German => "{0} Tabs geschlossen",
        },
        TextKey::PreviewShown => match lang {
            Language::English => "Preview pane shown",
            Language::Turkish => "Önizleme bölmesi gösterildi",
            Language::German => "Vorschaubereich angezeigt",
        },
        TextKey::PreviewHidden => match lang {
            Language::English => "Preview pane hidden",
            Language::Turkish => "Önizleme bölmesi gizlendi",
            Language::German => "Vorschaubereich ausgeblendet",
        },
        TextKey::CouldNotSaveConfig => match lang {
            Language::English => "Could not save config: {0}",
            Language::Turkish => "Yapılandırma kaydedilemedi: {0}",
            Language::German => "Konfiguration konnte nicht gespeichert werden: {0}",
        },
        TextKey::ConfigDirUnavailable => match lang {
            Language::English => "could not determine the config directory",
            Language::Turkish => "yapılandırma dizini belirlenemedi",
            Language::German => "Konfigurationsverzeichnis konnte nicht ermittelt werden",
        },
        TextKey::CouldNotOpenFolderPicker => match lang {
            Language::English => "Could not open folder picker: {0}",
            Language::Turkish => "Klasör seçici açılamadı: {0}",
            Language::German => "Ordnerauswahl konnte nicht geöffnet werden: {0}",
        },
        TextKey::FolderPickerClosed => match lang {
            Language::English => "Folder picker closed unexpectedly",
            Language::Turkish => "Klasör seçici beklenmedik şekilde kapandı",
            Language::German => "Ordnerauswahl wurde unerwartet geschlossen",
        },
        TextKey::CouldNotListFiles => match lang {
            Language::English => "Could not list files: {0}",
            Language::Turkish => "Dosyalar listelenemedi: {0}",
            Language::German => "Dateien konnten nicht aufgelistet werden: {0}",
        },
        TextKey::OpenedReadOnly => match lang {
            Language::English => "Opened read-only: {0} is larger than 2 MB",
            Language::Turkish => "Salt okunur açıldı: {0} 2 MB'den büyük",
            Language::German => "Schreibgeschützt geöffnet: {0} ist größer als 2 MB",
        },
        TextKey::CouldNotParseFile => match lang {
            Language::English => "Could not parse {0}: {1}",
            Language::Turkish => "{0} ayrıştırılamadı: {1}",
            Language::German => "{0} konnte nicht verarbeitet werden: {1}",
        },
        TextKey::SearchFailed => match lang {
            Language::English => "Search failed: {0}",
            Language::Turkish => "Arama başarısız: {0}",
            Language::German => "Suche fehlgeschlagen: {0}",
        },
        TextKey::FileNotText => match lang {
            Language::English => "{0} is not a text file (binary data)",
            Language::Turkish => "{0} bir metin dosyası değil (ikili veri)",
            Language::German => "{0} ist keine Textdatei (Binärdaten)",
        },
        TextKey::FileTooLarge => match lang {
            Language::English => "{0} is too large to open (limit 2 MB)",
            Language::Turkish => "{0} açılamayacak kadar büyük (sınır 2 MB)",
            Language::German => "{0} ist zu groß zum Öffnen (Grenze 2 MB)",
        },
        TextKey::FileOutsideWorkspace => match lang {
            Language::English => "{0} is outside the workspace",
            Language::Turkish => "{0} çalışma alanının dışında",
            Language::German => "{0} liegt außerhalb des Arbeitsbereichs",
        },
        TextKey::CouldNotOpen => match lang {
            Language::English => "Could not open {0}: {1}",
            Language::Turkish => "{0} açılamadı: {1}",
            Language::German => "{0} konnte nicht geöffnet werden: {1}",
        },
        TextKey::PdfPreviewRequires => match lang {
            Language::English => {
                "PDF preview requires {0} (poppler-utils). Install it to view PDFs."
            }
            Language::Turkish => {
                "PDF önizlemesi {0} (poppler-utils) gerektirir. PDF'leri görüntülemek için yükleyin."
            }
            Language::German => {
                "Für die PDF-Vorschau wird {0} (poppler-utils) benötigt. Installieren Sie es, um PDFs anzuzeigen."
            }
        },
        TextKey::PdfCouldNotLoad => match lang {
            Language::English => "Could not load PDF: {0}",
            Language::Turkish => "PDF yüklenemedi: {0}",
            Language::German => "PDF konnte nicht geladen werden: {0}",
        },
        TextKey::Search => match lang {
            Language::English => "Search",
            Language::Turkish => "Ara",
            Language::German => "Suchen",
        },
        TextKey::SearchTypeToSearch => match lang {
            Language::English => "Type to search",
            Language::Turkish => "Aramak için yazın",
            Language::German => "Zum Suchen tippen",
        },
        TextKey::Searching => match lang {
            Language::English => "Searching…",
            Language::Turkish => "Aranıyor…",
            Language::German => "Suche läuft…",
        },
        TextKey::NoResults => match lang {
            Language::English => "No results",
            Language::Turkish => "Sonuç yok",
            Language::German => "Keine Ergebnisse",
        },
        TextKey::OneResult => match lang {
            Language::English => "1 result",
            Language::Turkish => "1 sonuç",
            Language::German => "1 Ergebnis",
        },
        TextKey::NResults => match lang {
            Language::English => "{0} results",
            Language::Turkish => "{0} sonuç",
            Language::German => "{0} Ergebnisse",
        },
        TextKey::Open => match lang {
            Language::English => "Open",
            Language::Turkish => "Aç",
            Language::German => "Öffnen",
        },
        TextKey::Toggle => match lang {
            Language::English => "Toggle",
            Language::Turkish => "Aç/Kapat",
            Language::German => "Umschalten",
        },
        TextKey::NewFile => match lang {
            Language::English => "New File",
            Language::Turkish => "Yeni Dosya",
            Language::German => "Neue Datei",
        },
        TextKey::NewFolder => match lang {
            Language::English => "New Folder",
            Language::Turkish => "Yeni Klasör",
            Language::German => "Neuer Ordner",
        },
        TextKey::Rename => match lang {
            Language::English => "Rename",
            Language::Turkish => "Yeniden Adlandır",
            Language::German => "Umbenennen",
        },
        TextKey::Duplicate => match lang {
            Language::English => "Duplicate",
            Language::Turkish => "Çoğalt",
            Language::German => "Duplizieren",
        },
        TextKey::CopyPath => match lang {
            Language::English => "Copy Path",
            Language::Turkish => "Yolu Kopyala",
            Language::German => "Pfad kopieren",
        },
        TextKey::CopyName => match lang {
            Language::English => "Copy Name",
            Language::Turkish => "Adı Kopyala",
            Language::German => "Namen kopieren",
        },
        TextKey::CopyPaths => match lang {
            Language::English => "Copy Paths",
            Language::Turkish => "Yolları Kopyala",
            Language::German => "Pfade kopieren",
        },
        TextKey::Refresh => match lang {
            Language::English => "Refresh",
            Language::Turkish => "Yenile",
            Language::German => "Aktualisieren",
        },
        TextKey::RevealInFileManager => match lang {
            Language::English => "Reveal in File Manager",
            Language::Turkish => "Klasörde Göster",
            Language::German => "Im Dateimanager anzeigen",
        },
        TextKey::Delete => match lang {
            Language::English => "Delete",
            Language::Turkish => "Sil",
            Language::German => "Löschen",
        },
        TextKey::DeleteNItems => match lang {
            Language::English => "Delete {0} items",
            Language::Turkish => "{0} öğeyi sil",
            Language::German => "{0} Elemente löschen",
        },
        TextKey::Close => match lang {
            Language::English => "Close",
            Language::Turkish => "Kapat",
            Language::German => "Schließen",
        },
        TextKey::CloseOthers => match lang {
            Language::English => "Close Others",
            Language::Turkish => "Diğerlerini Kapat",
            Language::German => "Andere schließen",
        },
        TextKey::CloseAll => match lang {
            Language::English => "Close All",
            Language::Turkish => "Tümünü Kapat",
            Language::German => "Alle schließen",
        },
        TextKey::Cut => match lang {
            Language::English => "Cut",
            Language::Turkish => "Kes",
            Language::German => "Ausschneiden",
        },
        TextKey::Copy => match lang {
            Language::English => "Copy",
            Language::Turkish => "Kopyala",
            Language::German => "Kopieren",
        },
        TextKey::Paste => match lang {
            Language::English => "Paste",
            Language::Turkish => "Yapıştır",
            Language::German => "Einfügen",
        },
        TextKey::SelectAll => match lang {
            Language::English => "Select All",
            Language::Turkish => "Tümünü Seç",
            Language::German => "Alles auswählen",
        },
        TextKey::TreeEmpty => match lang {
            Language::English => "Folder is empty",
            Language::Turkish => "Klasör boş",
            Language::German => "Ordner ist leer",
        },
        TextKey::SelectSingleToRename => match lang {
            Language::English => "Select a single file or folder to rename",
            Language::Turkish => "Yeniden adlandırmak için tek bir dosya veya klasör seçin",
            Language::German => {
                "Wählen Sie eine einzelne Datei oder einen Ordner zum Umbenennen aus"
            }
        },
        TextKey::SelectToRename => match lang {
            Language::English => "Select a file or folder to rename",
            Language::Turkish => "Yeniden adlandırmak için bir dosya veya klasör seçin",
            Language::German => "Wählen Sie eine Datei oder einen Ordner zum Umbenennen aus",
        },
        TextKey::CannotRenameRoot => match lang {
            Language::English => "Cannot rename the workspace root",
            Language::Turkish => "Çalışma alanı kökü yeniden adlandırılamaz",
            Language::German => "Der Arbeitsbereichsstamm kann nicht umbenannt werden",
        },
        TextKey::SelectToDelete => match lang {
            Language::English => "Select a file or folder to delete",
            Language::Turkish => "Silmek için bir dosya veya klasör seçin",
            Language::German => "Wählen Sie eine Datei oder einen Ordner zum Löschen aus",
        },
        TextKey::CannotDeleteRoot => match lang {
            Language::English => "Cannot delete the workspace root",
            Language::Turkish => "Çalışma alanı kökü silinemez",
            Language::German => "Der Arbeitsbereichsstamm kann nicht gelöscht werden",
        },
        TextKey::NameCannotBeEmpty => match lang {
            Language::English => "Name cannot be empty",
            Language::Turkish => "Ad boş olamaz",
            Language::German => "Der Name darf nicht leer sein",
        },
        TextKey::Created => match lang {
            Language::English => "Created {0}",
            Language::Turkish => "{0} oluşturuldu",
            Language::German => "{0} erstellt",
        },
        TextKey::CouldNotCreate => match lang {
            Language::English => "Could not create {0}: {1}",
            Language::Turkish => "{0} oluşturulamadı: {1}",
            Language::German => "{0} konnte nicht erstellt werden: {1}",
        },
        TextKey::CreatedFolder => match lang {
            Language::English => "Created folder {0}",
            Language::Turkish => "{0} klasörü oluşturuldu",
            Language::German => "Ordner {0} erstellt",
        },
        TextKey::CouldNotCreateFolder => match lang {
            Language::English => "Could not create folder {0}: {1}",
            Language::Turkish => "{0} klasörü oluşturulamadı: {1}",
            Language::German => "Ordner {0} konnte nicht erstellt werden: {1}",
        },
        TextKey::RenamedTo => match lang {
            Language::English => "Renamed to {0}",
            Language::Turkish => "{0} olarak yeniden adlandırıldı",
            Language::German => "In {0} umbenannt",
        },
        TextKey::CouldNotRename => match lang {
            Language::English => "Could not rename {0}: {1}",
            Language::Turkish => "{0} yeniden adlandırılamadı: {1}",
            Language::German => "{0} konnte nicht umbenannt werden: {1}",
        },
        TextKey::CouldNotDelete => match lang {
            Language::English => "Could not delete {0}: {1}",
            Language::Turkish => "{0} silinemedi: {1}",
            Language::German => "{0} konnte nicht gelöscht werden: {1}",
        },
        TextKey::DeletedOneItem => match lang {
            Language::English => "Deleted 1 item",
            Language::Turkish => "1 öğe silindi",
            Language::German => "1 Element gelöscht",
        },
        TextKey::DeletedItem => match lang {
            Language::English => "Deleted {0}",
            Language::Turkish => "{0} silindi",
            Language::German => "{0} gelöscht",
        },
        TextKey::DeletedNItems => match lang {
            Language::English => "Deleted {0} items",
            Language::Turkish => "{0} öğe silindi",
            Language::German => "{0} Elemente gelöscht",
        },
        TextKey::DuplicatedAs => match lang {
            Language::English => "Duplicated as {0}",
            Language::Turkish => "{0} olarak çoğaltıldı",
            Language::German => "Als {0} dupliziert",
        },
        TextKey::DuplicatedNItems => match lang {
            Language::English => "Duplicated {0} items",
            Language::Turkish => "{0} öğe çoğaltıldı",
            Language::German => "{0} Elemente dupliziert",
        },
        TextKey::CouldNotDuplicate => match lang {
            Language::English => "Could not duplicate {0}: {1}",
            Language::Turkish => "{0} çoğaltılamadı: {1}",
            Language::German => "{0} konnte nicht dupliziert werden: {1}",
        },
        TextKey::CopiedPath => match lang {
            Language::English => "Copied path: {0}",
            Language::Turkish => "Yol kopyalandı: {0}",
            Language::German => "Pfad kopiert: {0}",
        },
        TextKey::CopiedName => match lang {
            Language::English => "Copied name: {0}",
            Language::Turkish => "Ad kopyalandı: {0}",
            Language::German => "Name kopiert: {0}",
        },
        TextKey::CopiedPaths => match lang {
            Language::English => "Copied {0} paths",
            Language::Turkish => "{0} yol kopyalandı",
            Language::German => "{0} Pfade kopiert",
        },
        TextKey::Refreshed => match lang {
            Language::English => "Refreshed",
            Language::Turkish => "Yenilendi",
            Language::German => "Aktualisiert",
        },
        TextKey::Revealed => match lang {
            Language::English => "Revealed {0}",
            Language::Turkish => "{0} gösterildi",
            Language::German => "{0} angezeigt",
        },
        TextKey::CouldNotReveal => match lang {
            Language::English => "Could not reveal {0}: {1}",
            Language::Turkish => "{0} gösterilemedi: {1}",
            Language::German => "{0} konnte nicht angezeigt werden: {1}",
        },
        TextKey::CouldNotBuildReveal => match lang {
            Language::English => "Could not build reveal command",
            Language::Turkish => "Gösterme komutu oluşturulamadı",
            Language::German => "Befehl zum Anzeigen konnte nicht erstellt werden",
        },
        TextKey::CouldNotReadFolder => match lang {
            Language::English => "Could not read folder: {0}",
            Language::Turkish => "Klasör okunamadı: {0}",
            Language::German => "Ordner konnte nicht gelesen werden: {0}",
        },
        TextKey::CouldNotRefreshFolder => match lang {
            Language::English => "Could not refresh folder: {0}",
            Language::Turkish => "Klasör yenilenemedi: {0}",
            Language::German => "Ordner konnte nicht aktualisiert werden: {0}",
        },
        TextKey::CouldNotOpenFolderItem => match lang {
            Language::English => "Could not open {0}: {1}",
            Language::Turkish => "{0} açılamadı: {1}",
            Language::German => "{0} konnte nicht geöffnet werden: {1}",
        },
        TextKey::PaletteGoTo => match lang {
            Language::English => "Go to file or run a command",
            Language::Turkish => "Dosyaya git veya bir komut çalıştır",
            Language::German => "Zu Datei wechseln oder Befehl ausführen",
        },
        TextKey::NoMatches => match lang {
            Language::English => "No matches",
            Language::Turkish => "Eşleşme yok",
            Language::German => "Keine Treffer",
        },
        TextKey::PaletteCommandDetail => match lang {
            Language::English => "Command",
            Language::Turkish => "Komut",
            Language::German => "Befehl",
        },
        TextKey::CommandSetLanguage => match lang {
            Language::English => "Language: {0}",
            Language::Turkish => "Dil: {0}",
            Language::German => "Sprache: {0}",
        },
        TextKey::StatusLanguage => match lang {
            Language::English => "Language: {0}",
            Language::Turkish => "Dil: {0}",
            Language::German => "Sprache: {0}",
        },
        TextKey::NewFileRootMsg => match lang {
            Language::English => "Create a new file in the workspace root.",
            Language::Turkish => "Çalışma alanı kökünde yeni bir dosya oluşturun.",
            Language::German => "Erstellen Sie eine neue Datei im Arbeitsbereichsstamm.",
        },
        TextKey::NewFileInMsg => match lang {
            Language::English => "Create a new file in {0}.",
            Language::Turkish => "{0} içinde yeni bir dosya oluşturun.",
            Language::German => "Erstellen Sie eine neue Datei in {0}.",
        },
        TextKey::NewFolderRootMsg => match lang {
            Language::English => "Create a new folder in the workspace root.",
            Language::Turkish => "Çalışma alanı kökünde yeni bir klasör oluşturun.",
            Language::German => "Erstellen Sie einen neuen Ordner im Arbeitsbereichsstamm.",
        },
        TextKey::NewFolderInMsg => match lang {
            Language::English => "Create a new folder in {0}.",
            Language::Turkish => "{0} içinde yeni bir klasör oluşturun.",
            Language::German => "Erstellen Sie einen neuen Ordner in {0}.",
        },
        TextKey::RenameMsg => match lang {
            Language::English => "Rename \"{0}\".",
            Language::Turkish => "\"{0}\" öğesini yeniden adlandırın.",
            Language::German => "\"{0}\" umbenennen.",
        },
        TextKey::DeleteItemConfirm => match lang {
            Language::English => "Delete \"{0}\"? This cannot be undone.",
            Language::Turkish => "\"{0}\" silinsin mi? Bu işlem geri alınamaz.",
            Language::German => "\"{0}\" löschen? Dies kann nicht rückgängig gemacht werden.",
        },
        TextKey::DeleteNSelectedConfirm => match lang {
            Language::English => "Delete {0} selected items? This cannot be undone.",
            Language::Turkish => "Seçilen {0} öğe silinsin mi? Bu işlem geri alınamaz.",
            Language::German => {
                "{0} ausgewählte Elemente löschen? Dies kann nicht rückgängig gemacht werden."
            }
        },
        TextKey::UnsavedChangesTitle => match lang {
            Language::English => "Unsaved Changes",
            Language::Turkish => "Kaydedilmemiş Değişiklikler",
            Language::German => "Ungespeicherte Änderungen",
        },
        TextKey::UnsavedCloseMsg => match lang {
            Language::English => "\"{0}\" has unsaved changes. Save before closing?",
            Language::Turkish => {
                "\"{0}\" kaydedilmemiş değişiklikler içeriyor. Kapatmadan önce kaydedilsin mi?"
            }
            Language::German => {
                "\"{0}\" hat ungespeicherte Änderungen. Vor dem Schließen speichern?"
            }
        },
        TextKey::UnsavedBulkOneMsg => match lang {
            Language::English => "1 tab has unsaved changes. Save all before closing?",
            Language::Turkish => {
                "1 sekmede kaydedilmemiş değişiklik var. Kapatmadan önce tümü kaydedilsin mi?"
            }
            Language::German => {
                "1 Tab hat ungespeicherte Änderungen. Alle vor dem Schließen speichern?"
            }
        },
        TextKey::UnsavedBulkManyMsg => match lang {
            Language::English => "{0} tabs have unsaved changes. Save all before closing?",
            Language::Turkish => {
                "{0} sekmede kaydedilmemiş değişiklik var. Kapatmadan önce tümü kaydedilsin mi?"
            }
            Language::German => {
                "{0} Tabs haben ungespeicherte Änderungen. Alle vor dem Schließen speichern?"
            }
        },
        TextKey::UnsavedQuitMsg => match lang {
            Language::English => "You have unsaved changes. Save all changes before quitting?",
            Language::Turkish => {
                "Kaydedilmemiş değişiklikleriniz var. Çıkmadan önce tüm değişiklikler kaydedilsin mi?"
            }
            Language::German => {
                "Sie haben ungespeicherte Änderungen. Alle Änderungen vor dem Beenden speichern?"
            }
        },
        TextKey::Cancel => match lang {
            Language::English => "Cancel",
            Language::Turkish => "İptal",
            Language::German => "Abbrechen",
        },
        TextKey::Create => match lang {
            Language::English => "Create",
            Language::Turkish => "Oluştur",
            Language::German => "Erstellen",
        },
        TextKey::Save => match lang {
            Language::English => "Save",
            Language::Turkish => "Kaydet",
            Language::German => "Speichern",
        },
        TextKey::DontSave => match lang {
            Language::English => "Don't Save",
            Language::Turkish => "Kaydetme",
            Language::German => "Nicht speichern",
        },
        TextKey::DiscardAll => match lang {
            Language::English => "Discard All",
            Language::Turkish => "Tümünü At",
            Language::German => "Alle verwerfen",
        },
        TextKey::SaveAll => match lang {
            Language::English => "Save All",
            Language::Turkish => "Tümünü Kaydet",
            Language::German => "Alle speichern",
        },
        TextKey::FormatBold => match lang {
            Language::English => "Bold",
            Language::Turkish => "Kalın",
            Language::German => "Fett",
        },
        TextKey::FormatItalic => match lang {
            Language::English => "Italic",
            Language::Turkish => "İtalik",
            Language::German => "Kursiv",
        },
        TextKey::FormatStrikethrough => match lang {
            Language::English => "Strikethrough",
            Language::Turkish => "Üstü Çizili",
            Language::German => "Durchgestrichen",
        },
        TextKey::FormatInlineCode => match lang {
            Language::English => "Inline Code",
            Language::Turkish => "Satır İçi Kod",
            Language::German => "Inline-Code",
        },
        TextKey::FormatHeading1 => match lang {
            Language::English => "Heading 1",
            Language::Turkish => "Başlık 1",
            Language::German => "Überschrift 1",
        },
        TextKey::FormatHeading2 => match lang {
            Language::English => "Heading 2",
            Language::Turkish => "Başlık 2",
            Language::German => "Überschrift 2",
        },
        TextKey::FormatHeading3 => match lang {
            Language::English => "Heading 3",
            Language::Turkish => "Başlık 3",
            Language::German => "Überschrift 3",
        },
        TextKey::FormatBulletList => match lang {
            Language::English => "Bullet List",
            Language::Turkish => "Madde Listesi",
            Language::German => "Aufzählung",
        },
        TextKey::FormatNumberedList => match lang {
            Language::English => "Numbered List",
            Language::Turkish => "Numaralı Liste",
            Language::German => "Nummerierte Liste",
        },
        TextKey::FormatTaskList => match lang {
            Language::English => "Task List",
            Language::Turkish => "Görev Listesi",
            Language::German => "Aufgabenliste",
        },
        TextKey::FormatQuote => match lang {
            Language::English => "Quote",
            Language::Turkish => "Alıntı",
            Language::German => "Zitat",
        },
        TextKey::FormatCodeBlock => match lang {
            Language::English => "Code Block",
            Language::Turkish => "Kod Bloğu",
            Language::German => "Codeblock",
        },
        TextKey::FormatLink => match lang {
            Language::English => "Link",
            Language::Turkish => "Bağlantı",
            Language::German => "Link",
        },
        TextKey::ToolbarBold => match lang {
            Language::English => "B",
            Language::Turkish => "K",
            Language::German => "F",
        },
        TextKey::ToolbarItalic => match lang {
            Language::English => "I",
            Language::Turkish => "İ",
            Language::German => "K",
        },
        TextKey::ToolbarStrikethrough => match lang {
            Language::English => "S",
            Language::Turkish => "S",
            Language::German => "S",
        },
        TextKey::ToolbarInlineCode => match lang {
            Language::English => "`code`",
            Language::Turkish => "`kod`",
            Language::German => "`Code`",
        },
        TextKey::FileKindMarkdown => match lang {
            Language::English => "Markdown",
            Language::Turkish => "Markdown",
            Language::German => "Markdown",
        },
        TextKey::FileKindHtml => match lang {
            Language::English => "HTML",
            Language::Turkish => "HTML",
            Language::German => "HTML",
        },
        TextKey::FileKindPdf => match lang {
            Language::English => "PDF",
            Language::Turkish => "PDF",
            Language::German => "PDF",
        },
        TextKey::FileKindPlain => match lang {
            Language::English => "Plain text",
            Language::Turkish => "Düz metin",
            Language::German => "Nur Text",
        },
        TextKey::FileKindDocx => match lang {
            Language::English => "Word Document",
            Language::Turkish => "Word Belgesi",
            Language::German => "Word-Dokument",
        },
        TextKey::FileKindXlsx => match lang {
            Language::English => "Excel Spreadsheet",
            Language::Turkish => "Excel Tablosu",
            Language::German => "Excel-Tabelle",
        },
        TextKey::FileKindPptx => match lang {
            Language::English => "PowerPoint Presentation",
            Language::Turkish => "PowerPoint Sunumu",
            Language::German => "PowerPoint-Präsentation",
        },
        TextKey::FileKindCsv => match lang {
            Language::English => "CSV Spreadsheet",
            Language::Turkish => "CSV Tablosu",
            Language::German => "CSV-Tabelle",
        },
        TextKey::PreviewError => match lang {
            Language::English => "Preview error: {0}",
            Language::Turkish => "Önizleme hatası: {0}",
            Language::German => "Vorschaufehler: {0}",
        },
        TextKey::NothingToPreview => match lang {
            Language::English => "Nothing to preview",
            Language::Turkish => "Önizlenecek içerik yok",
            Language::German => "Nichts anzuzeigen",
        },
        TextKey::PreviewPlaceholder => match lang {
            Language::English => "Preview",
            Language::Turkish => "Önizleme",
            Language::German => "Vorschau",
        },
        TextKey::PreviewImageFallback => match lang {
            Language::English => "[image] {0}",
            Language::Turkish => "[resim] {0}",
            Language::German => "[Bild] {0}",
        },
        TextKey::PreviewImageAltFallback => match lang {
            Language::English => "[image: {0}] {1}",
            Language::Turkish => "[resim: {0}] {1}",
            Language::German => "[Bild: {0}] {1}",
        },
        TextKey::PdfDpiLabel => match lang {
            Language::English => "{0} DPI",
            Language::Turkish => "{0} DPI",
            Language::German => "{0} DPI",
        },
        TextKey::PdfStatusPage => match lang {
            Language::English => "Page {0} / {1} · {2}",
            Language::Turkish => "Sayfa {0} / {1} · {2}",
            Language::German => "Seite {0} / {1} · {2}",
        },
        TextKey::PdfPageLabel => match lang {
            Language::English => "Page {0} / {1}",
            Language::Turkish => "Sayfa {0} / {1}",
            Language::German => "Seite {0} / {1}",
        },
        TextKey::PdfPageEmpty => match lang {
            Language::English => "Page - / -",
            Language::Turkish => "Sayfa - / -",
            Language::German => "Seite - / -",
        },
        TextKey::PdfPrev => match lang {
            Language::English => "Prev",
            Language::Turkish => "Önceki",
            Language::German => "Zurück",
        },
        TextKey::PdfNext => match lang {
            Language::English => "Next",
            Language::Turkish => "Sonraki",
            Language::German => "Weiter",
        },
        TextKey::PdfCouldNotDisplay => match lang {
            Language::English => "Could not display PDF",
            Language::Turkish => "PDF görüntülenemedi",
            Language::German => "PDF konnte nicht angezeigt werden",
        },
        TextKey::PdfLoadingPage => match lang {
            Language::English => "Loading page {0} of {1}…",
            Language::Turkish => "{0}/{1}. sayfa yükleniyor…",
            Language::German => "Seite {0} von {1} wird geladen…",
        },
        TextKey::PdfLoading => match lang {
            Language::English => "Loading PDF…",
            Language::Turkish => "PDF yükleniyor…",
            Language::German => "PDF wird geladen…",
        },
        TextKey::PdfNoPdfOpen => match lang {
            Language::English => "No PDF open",
            Language::Turkish => "Açık PDF yok",
            Language::German => "Keine PDF geöffnet",
        },
        TextKey::PdfCouldNotDisplayRendered => match lang {
            Language::English => "Could not display rendered page.",
            Language::Turkish => "Oluşturulan sayfa görüntülenemedi.",
            Language::German => "Gerenderte Seite konnte nicht angezeigt werden.",
        },
        TextKey::PdfNoPageRendered => match lang {
            Language::English => "No page rendered",
            Language::Turkish => "Oluşturulmuş sayfa yok",
            Language::German => "Keine Seite gerendert",
        },
        TextKey::StatusCursorSuffix => match lang {
            Language::English => " · Ln {0}, Col {1}",
            Language::Turkish => " · Sat {0}, Süt {1}",
            Language::German => " · Zeile {0}, Spalte {1}",
        },
        TextKey::StatusReadOnlySuffix => match lang {
            Language::English => " · read-only",
            Language::Turkish => " · salt okunur",
            Language::German => " · schreibgeschützt",
        },
        TextKey::StatusModifiedSuffix => match lang {
            Language::English => " · modified",
            Language::Turkish => " · değiştirildi",
            Language::German => " · geändert",
        },
        TextKey::PlaceholderEditorUnavailable => match lang {
            Language::English => "Editor unavailable.",
            Language::Turkish => "Düzenleyici kullanılamıyor.",
            Language::German => "Editor nicht verfügbar.",
        },
        TextKey::PlaceholderHtmlUnavailable => match lang {
            Language::English => "HTML preview unavailable.",
            Language::Turkish => "HTML önizlemesi kullanılamıyor.",
            Language::German => "HTML-Vorschau nicht verfügbar.",
        },
        TextKey::PlaceholderPdfUnavailable => match lang {
            Language::English => "PDF preview unavailable.",
            Language::Turkish => "PDF önizlemesi kullanılamıyor.",
            Language::German => "PDF-Vorschau nicht verfügbar.",
        },
        TextKey::PlaceholderOfficeUnavailable => match lang {
            Language::English => "Document preview unavailable.",
            Language::Turkish => "Belge önizlemesi kullanılamıyor.",
            Language::German => "Dokumentvorschau nicht verfügbar.",
        },
        TextKey::PdfRotateLeft => match lang {
            Language::English => "Rotate Left",
            Language::Turkish => "Sola Döndür",
            Language::German => "Nach links drehen",
        },
        TextKey::PdfRotateRight => match lang {
            Language::English => "Rotate Right",
            Language::Turkish => "Sağa Döndür",
            Language::German => "Nach rechts drehen",
        },
        TextKey::PdfMoveUp => match lang {
            Language::English => "Move Page Up",
            Language::Turkish => "Sayfayı Yukarı Taşı",
            Language::German => "Seite nach oben",
        },
        TextKey::PdfMoveDown => match lang {
            Language::English => "Move Page Down",
            Language::Turkish => "Sayfayı Aşağı Taşı",
            Language::German => "Seite nach unten",
        },
        TextKey::PdfInsertBlank => match lang {
            Language::English => "Insert Blank Page",
            Language::Turkish => "Boş Sayfa Ekle",
            Language::German => "Leere Seite einfügen",
        },
        TextKey::PdfDeletePage => match lang {
            Language::English => "Delete Page",
            Language::Turkish => "Sayfayı Sil",
            Language::German => "Seite löschen",
        },
        TextKey::PdfMerge => match lang {
            Language::English => "Merge PDF…",
            Language::Turkish => "PDF Birleştir…",
            Language::German => "PDF zusammenführen…",
        },
        TextKey::PdfToolSelect => match lang {
            Language::English => "Select",
            Language::Turkish => "Seç",
            Language::German => "Auswählen",
        },
        TextKey::PdfToolBox => match lang {
            Language::English => "Box",
            Language::Turkish => "Kutu",
            Language::German => "Rechteck",
        },
        TextKey::PdfToolHighlight => match lang {
            Language::English => "Highlight",
            Language::Turkish => "Vurgula",
            Language::German => "Hervorheben",
        },
        TextKey::PdfToolInk => match lang {
            Language::English => "Ink",
            Language::Turkish => "Mürekkep",
            Language::German => "Freihand",
        },
        TextKey::PdfToolNote => match lang {
            Language::English => "Note",
            Language::Turkish => "Not",
            Language::German => "Notiz",
        },
        TextKey::PdfToolText => match lang {
            Language::English => "Text",
            Language::Turkish => "Metin",
            Language::German => "Text",
        },
        TextKey::PdfStatusRotated => match lang {
            Language::English => "Page rotated",
            Language::Turkish => "Sayfa döndürüldü",
            Language::German => "Seite gedreht",
        },
        TextKey::PdfStatusMoved => match lang {
            Language::English => "Page moved",
            Language::Turkish => "Sayfa taşındı",
            Language::German => "Seite verschoben",
        },
        TextKey::PdfStatusInserted => match lang {
            Language::English => "Blank page inserted",
            Language::Turkish => "Boş sayfa eklendi",
            Language::German => "Leere Seite eingefügt",
        },
        TextKey::PdfStatusDeleted => match lang {
            Language::English => "Page deleted",
            Language::Turkish => "Sayfa silindi",
            Language::German => "Seite gelöscht",
        },
        TextKey::PdfStatusMerged => match lang {
            Language::English => "PDF merged",
            Language::Turkish => "PDF birleştirildi",
            Language::German => "PDF zusammengeführt",
        },
        TextKey::PdfStatusAnnotationAdded => match lang {
            Language::English => "Annotation added",
            Language::Turkish => "Açıklama eklendi",
            Language::German => "Anmerkung hinzugefügt",
        },
        TextKey::PdfStatusNoteAdded => match lang {
            Language::English => "Note added",
            Language::Turkish => "Not eklendi",
            Language::German => "Notiz hinzugefügt",
        },
        TextKey::PdfStatusTextAdded => match lang {
            Language::English => "Text added",
            Language::Turkish => "Metin eklendi",
            Language::German => "Text hinzugefügt",
        },
        TextKey::PdfStatusTextMoved => match lang {
            Language::English => "Text moved",
            Language::Turkish => "Metin taşındı",
            Language::German => "Text verschoben",
        },
        TextKey::PdfStatusTextRemoved => match lang {
            Language::English => "Text removed",
            Language::Turkish => "Metin silindi",
            Language::German => "Text entfernt",
        },
        TextKey::PdfDeleteText => match lang {
            Language::English => "Delete Text",
            Language::Turkish => "Metni Sil",
            Language::German => "Text löschen",
        },
        TextKey::PdfEditFailed => match lang {
            Language::English => "PDF edit failed: {0}",
            Language::Turkish => "PDF düzenlenemedi: {0}",
            Language::German => "PDF-Bearbeitung fehlgeschlagen: {0}",
        },
        TextKey::PdfMergeToolMissing => match lang {
            Language::English => {
                "PDF merge requires {0} (poppler-utils). Install it to merge PDFs."
            }
            Language::Turkish => {
                "PDF birleştirme {0} (poppler-utils) gerektirir. PDF'leri birleştirmek için yükleyin."
            }
            Language::German => {
                "Zum Zusammenführen von PDFs wird {0} (poppler-utils) benötigt. Installieren Sie es."
            }
        },
        TextKey::PdfDeleteConfirmTitle => match lang {
            Language::English => "Delete Page",
            Language::Turkish => "Sayfayı Sil",
            Language::German => "Seite löschen",
        },
        TextKey::PdfDeleteConfirmMsg => match lang {
            Language::English => "Delete page {0}? This cannot be undone.",
            Language::Turkish => "Sayfa {0} silinsin mi? Bu işlem geri alınamaz.",
            Language::German => "Seite {0} löschen? Dies kann nicht rückgängig gemacht werden.",
        },
        TextKey::PdfNoteTitle => match lang {
            Language::English => "Add Note",
            Language::Turkish => "Not Ekle",
            Language::German => "Notiz hinzufügen",
        },
        TextKey::PdfNotePrompt => match lang {
            Language::English => "Enter a note for page {0}:",
            Language::Turkish => "Sayfa {0} için bir not girin:",
            Language::German => "Notiz für Seite {0} eingeben:",
        },
        TextKey::PdfTextTitle => match lang {
            Language::English => "Add Text",
            Language::Turkish => "Metin Ekle",
            Language::German => "Text hinzufügen",
        },
        TextKey::PdfTextPrompt => match lang {
            Language::English => "Enter text for page {0}:",
            Language::Turkish => "Sayfa {0} için metin girin:",
            Language::German => "Text für Seite {0} eingeben:",
        },
        TextKey::AddButton => match lang {
            Language::English => "Add",
            Language::Turkish => "Ekle",
            Language::German => "Hinzufügen",
        },
        TextKey::StatusReloadedFromDisk => match lang {
            Language::English => "Reloaded from disk",
            Language::Turkish => "Diskten yeniden yüklendi",
            Language::German => "Von Datenträger neu geladen",
        },
        TextKey::FileChangedConflict => match lang {
            Language::English => "File changed on disk; your unsaved changes were kept",
            Language::Turkish => "Dosya diskte değişti; kaydedilmemiş değişiklikleriniz korundu",
            Language::German => {
                "Datei auf dem Datenträger geändert; Ihre ungespeicherten Änderungen wurden beibehalten"
            }
        },
        TextKey::FileRemovedOnDisk => match lang {
            Language::English => "File removed on disk",
            Language::Turkish => "Dosya diskten kaldırıldı",
            Language::German => "Datei auf dem Datenträger entfernt",
        },
        TextKey::FileReloadFailed => match lang {
            Language::English => "Could not reload changed file: {0}",
            Language::Turkish => "Değişen dosya yeniden yüklenemedi: {0}",
            Language::German => "Geänderte Datei konnte nicht neu geladen werden: {0}",
        },
        TextKey::FileWatcherUnavailable => match lang {
            Language::English => "File watching unavailable: {0}",
            Language::Turkish => "Dosya izleme kullanılamıyor: {0}",
            Language::German => "Dateiüberwachung nicht verfügbar: {0}",
        },
        TextKey::PdfMergePickerFailed => match lang {
            Language::English => "Could not open file picker: {0}",
            Language::Turkish => "Dosya seçici açılamadı: {0}",
            Language::German => "Dateiauswahl konnte nicht geöffnet werden: {0}",
        },
        TextKey::PdfMergePickerClosed => match lang {
            Language::English => "File picker closed unexpectedly",
            Language::Turkish => "Dosya seçici beklenmedik şekilde kapandı",
            Language::German => "Dateiauswahl wurde unerwartet geschlossen",
        },
        TextKey::ExportPdf => match lang {
            Language::English => "Export as PDF…",
            Language::Turkish => "PDF olarak dışa aktar…",
            Language::German => "Als PDF exportieren…",
        },
        TextKey::ExportDocx => match lang {
            Language::English => "Export as DOCX…",
            Language::Turkish => "DOCX olarak dışa aktar…",
            Language::German => "Als DOCX exportieren…",
        },
        TextKey::ExportPptx => match lang {
            Language::English => "Export as PPTX…",
            Language::Turkish => "PPTX olarak dışa aktar…",
            Language::German => "Als PPTX exportieren…",
        },
        TextKey::ExportXlsx => match lang {
            Language::English => "Export as XLSX…",
            Language::Turkish => "XLSX olarak dışa aktar…",
            Language::German => "Als XLSX exportieren…",
        },
        TextKey::ExportCsv => match lang {
            Language::English => "Export as CSV…",
            Language::Turkish => "CSV olarak dışa aktar…",
            Language::German => "Als CSV exportieren…",
        },
        TextKey::CommandExportActivePdf => match lang {
            Language::English => "Export Active File as PDF",
            Language::Turkish => "Etkin Dosyayı PDF Olarak Dışa Aktar",
            Language::German => "Aktive Datei als PDF exportieren",
        },
        TextKey::CommandExportActiveDocx => match lang {
            Language::English => "Export Active File as DOCX",
            Language::Turkish => "Etkin Dosyayı DOCX Olarak Dışa Aktar",
            Language::German => "Aktive Datei als DOCX exportieren",
        },
        TextKey::CommandExportActivePptx => match lang {
            Language::English => "Export Active File as PPTX",
            Language::Turkish => "Etkin Dosyayı PPTX Olarak Dışa Aktar",
            Language::German => "Aktive Datei als PPTX exportieren",
        },
        TextKey::CommandExportActiveXlsx => match lang {
            Language::English => "Export Active File as XLSX",
            Language::Turkish => "Etkin Dosyayı XLSX Olarak Dışa Aktar",
            Language::German => "Aktive Datei als XLSX exportieren",
        },
        TextKey::CommandExportActiveCsv => match lang {
            Language::English => "Export Active File as CSV",
            Language::Turkish => "Etkin Dosyayı CSV Olarak Dışa Aktar",
            Language::German => "Aktive Datei als CSV exportieren",
        },
        TextKey::ExportedTo => match lang {
            Language::English => "Exported to {0}",
            Language::Turkish => "{0} konumuna dışa aktarıldı",
            Language::German => "Nach {0} exportiert",
        },
        TextKey::ExportFailed => match lang {
            Language::English => "Could not export PDF: {0}",
            Language::Turkish => "PDF dışa aktarılamadı: {0}",
            Language::German => "PDF konnte nicht exportiert werden: {0}",
        },
        TextKey::ExportUnsupported => match lang {
            Language::English => "This file cannot be exported as PDF",
            Language::Turkish => "Bu dosya PDF olarak dışa aktarılamaz",
            Language::German => "Diese Datei kann nicht als PDF exportiert werden",
        },
        TextKey::ExportDocxFailed => match lang {
            Language::English => "Could not export DOCX: {0}",
            Language::Turkish => "DOCX dışa aktarılamadı: {0}",
            Language::German => "DOCX konnte nicht exportiert werden: {0}",
        },
        TextKey::ExportDocxUnsupported => match lang {
            Language::English => "This file cannot be exported as DOCX",
            Language::Turkish => "Bu dosya DOCX olarak dışa aktarılamaz",
            Language::German => "Diese Datei kann nicht als DOCX exportiert werden",
        },
        TextKey::ExportPptxFailed => match lang {
            Language::English => "Could not export PPTX: {0}",
            Language::Turkish => "PPTX dışa aktarılamadı: {0}",
            Language::German => "PPTX konnte nicht exportiert werden: {0}",
        },
        TextKey::ExportPptxUnsupported => match lang {
            Language::English => "This file cannot be exported as PPTX",
            Language::Turkish => "Bu dosya PPTX olarak dışa aktarılamaz",
            Language::German => "Diese Datei kann nicht als PPTX exportiert werden",
        },
        TextKey::ExportXlsxFailed => match lang {
            Language::English => "Could not export XLSX: {0}",
            Language::Turkish => "XLSX dışa aktarılamadı: {0}",
            Language::German => "XLSX konnte nicht exportiert werden: {0}",
        },
        TextKey::ExportXlsxUnsupported => match lang {
            Language::English => "This file cannot be exported as XLSX",
            Language::Turkish => "Bu dosya XLSX olarak dışa aktarılamaz",
            Language::German => "Diese Datei kann nicht als XLSX exportiert werden",
        },
        TextKey::ExportCsvFailed => match lang {
            Language::English => "Could not export CSV: {0}",
            Language::Turkish => "CSV dışa aktarılamadı: {0}",
            Language::German => "CSV konnte nicht exportiert werden: {0}",
        },
        TextKey::ExportCsvUnsupported => match lang {
            Language::English => "This file cannot be exported as CSV",
            Language::Turkish => "Bu dosya CSV olarak dışa aktarılamaz",
            Language::German => "Diese Datei kann nicht als CSV exportiert werden",
        },
        TextKey::CommandSyncConfigure => match lang {
            Language::English => "Sync: Configure Remote…",
            Language::Turkish => "Eşitleme: Uzak Depoyu Yapılandır…",
            Language::German => "Synchronisierung: Remote konfigurieren…",
        },
        TextKey::CommandSyncNow => match lang {
            Language::English => "Sync: Sync Now",
            Language::Turkish => "Eşitleme: Şimdi Eşitle",
            Language::German => "Synchronisierung: Jetzt synchronisieren",
        },
        TextKey::CommandSyncStatus => match lang {
            Language::English => "Sync: Show Status",
            Language::Turkish => "Eşitleme: Durumu Göster",
            Language::German => "Synchronisierung: Status anzeigen",
        },
        TextKey::SyncConfigureTitle => match lang {
            Language::English => "Configure Sync Remote",
            Language::Turkish => "Eşitleme Uzak Deposunu Yapılandır",
            Language::German => "Sync-Remote konfigurieren",
        },
        TextKey::SyncConfigureMessage => match lang {
            Language::English => {
                "Enter the Git remote URL or path (https://…, git@…, or a local path). Authentication, if the remote requires it, uses the system Git credential helper or SSH agent; Notes never stores credentials."
            }
            Language::Turkish => {
                "Git uzak depo URL'sini veya yolunu girin (https://…, git@… veya yerel bir yol). Uzak depo gerektiriyorsa kimlik doğrulama sistem Git kimlik bilgisi yardımcısı veya SSH aracısıyla yapılır; Notes kimlik bilgilerini asla saklamaz."
            }
            Language::German => {
                "Git-Remote-URL oder Pfad eingeben (https://…, git@… oder ein lokaler Pfad). Falls das Remote Authentifizierung verlangt, nutzt Notes den Git-Credential-Helper oder SSH-Agent des Systems; Zugangsdaten werden nie gespeichert."
            }
        },
        TextKey::SyncRemoteEmpty => match lang {
            Language::English => "Remote URL cannot be empty",
            Language::Turkish => "Uzak depo URL'si boş olamaz",
            Language::German => "Remote-URL darf nicht leer sein",
        },
        TextKey::SyncRemoteHasCredentials => match lang {
            Language::English => {
                "Remote URL must not contain credentials; use the system Git credential helper or SSH agent"
            }
            Language::Turkish => {
                "Uzak depo URL'si kimlik bilgisi içeremez; sistem Git kimlik bilgisi yardımcısını veya SSH aracısını kullanın"
            }
            Language::German => {
                "Die Remote-URL darf keine Zugangsdaten enthalten; verwenden Sie den Git-Credential-Helper oder SSH-Agent des Systems"
            }
        },
        TextKey::SyncConfiguring => match lang {
            Language::English => "Configuring sync…",
            Language::Turkish => "Eşitleme yapılandırılıyor…",
            Language::German => "Synchronisierung wird konfiguriert…",
        },
        TextKey::SyncRemoteConfigured => match lang {
            Language::English => "Sync remote configured",
            Language::Turkish => "Eşitleme uzak deposu yapılandırıldı",
            Language::German => "Sync-Remote konfiguriert",
        },
        TextKey::SyncConfigureFailed => match lang {
            Language::English => "Could not configure sync: {0}",
            Language::Turkish => "Eşitleme yapılandırılamadı: {0}",
            Language::German => "Synchronisierung konnte nicht konfiguriert werden: {0}",
        },
        TextKey::SyncNotConfigured => match lang {
            Language::English => "Configure a sync remote first",
            Language::Turkish => "Önce bir eşitleme uzak deposu yapılandırın",
            Language::German => "Konfigurieren Sie zuerst ein Sync-Remote",
        },
        TextKey::SyncComplete => match lang {
            Language::English => "Sync complete",
            Language::Turkish => "Eşitleme tamamlandı",
            Language::German => "Synchronisierung abgeschlossen",
        },
        TextKey::SyncNothingToSync => match lang {
            Language::English => "Nothing to sync",
            Language::Turkish => "Eşitlenecek bir şey yok",
            Language::German => "Nichts zu synchronisieren",
        },
        TextKey::SyncFailed => match lang {
            Language::English => {
                "Sync failed: {0} (authentication is optional via your system Git credential helper or SSH agent; resolve conflicts in git)"
            }
            Language::Turkish => {
                "Eşitleme başarısız: {0} (kimlik doğrulama isteğe bağlıdır; sistem Git kimlik bilgisi yardımcısını veya SSH aracısını kullanın; çakışmaları git içinde çözün)"
            }
            Language::German => {
                "Synchronisierung fehlgeschlagen: {0} (Authentifizierung ist optional über den Git-Credential-Helper oder SSH-Agent des Systems; Konflikte in Git lösen)"
            }
        },
        TextKey::SyncStatusNotRepo => match lang {
            Language::English => "Not a git repository",
            Language::Turkish => "Bir git deposu değil",
            Language::German => "Kein Git-Repository",
        },
        TextKey::SyncStatusNotConfigured => match lang {
            Language::English => "Sync not configured",
            Language::Turkish => "Eşitleme yapılandırılmadı",
            Language::German => "Synchronisierung nicht konfiguriert",
        },
        TextKey::SyncStatusFailed => match lang {
            Language::English => "Could not read sync status: {0}",
            Language::Turkish => "Eşitleme durumu okunamadı: {0}",
            Language::German => "Sync-Status konnte nicht gelesen werden: {0}",
        },
        TextKey::SyncStatusSummary => match lang {
            Language::English => {
                "{0} · Branch: {1} · Remote: {2} · Dirty: {3} · Ahead: {4} · Behind: {5}"
            }
            Language::Turkish => {
                "{0} · Dal: {1} · Uzak: {2} · Değişiklik: {3} · İleri: {4} · Geri: {5}"
            }
            Language::German => {
                "{0} · Branch: {1} · Remote: {2} · Geändert: {3} · Voraus: {4} · Zurück: {5}"
            }
        },
        TextKey::SyncRepoLabel => match lang {
            Language::English => "Git repository",
            Language::Turkish => "Git deposu",
            Language::German => "Git-Repository",
        },
        TextKey::SyncDirtyYes => match lang {
            Language::English => "yes",
            Language::Turkish => "evet",
            Language::German => "ja",
        },
        TextKey::SyncDirtyNo => match lang {
            Language::English => "no",
            Language::Turkish => "hayır",
            Language::German => "nein",
        },
        TextKey::CommandCheckForUpdates => match lang {
            Language::English => "Check for Updates…",
            Language::Turkish => "Güncellemeleri Denetle…",
            Language::German => "Nach Updates suchen…",
        },
        TextKey::CommandInstallUpdate => match lang {
            Language::English => "Install Update",
            Language::Turkish => "Güncellemeyi Kur",
            Language::German => "Update installieren",
        },
        TextKey::StatusCheckingForUpdates => match lang {
            Language::English => "Checking for updates…",
            Language::Turkish => "Güncellemeler denetleniyor…",
            Language::German => "Updates werden gesucht…",
        },
        TextKey::StatusUpdateUpToDate => match lang {
            Language::English => "Notes is up to date",
            Language::Turkish => "Notes güncel",
            Language::German => "Notes ist auf dem neuesten Stand",
        },
        TextKey::StatusUpdateAvailable => match lang {
            Language::English => "Update available: v{0}",
            Language::Turkish => "Güncelleme mevcut: v{0}",
            Language::German => "Update verfügbar: v{0}",
        },
        TextKey::StatusUpdateCheckFailed => match lang {
            Language::English => "Could not check for updates: {0}",
            Language::Turkish => "Güncellemeler denetlenemedi: {0}",
            Language::German => "Updates konnten nicht gesucht werden: {0}",
        },
        TextKey::StatusUpdateDownloading => match lang {
            Language::English => "Downloading update…",
            Language::Turkish => "Güncelleme indiriliyor…",
            Language::German => "Update wird heruntergeladen…",
        },
        TextKey::StatusUpdateInstalledRestart => match lang {
            Language::English => "Update v{0} installed. Restart Notes to use it.",
            Language::Turkish => {
                "Güncelleme v{0} kuruldu. Kullanmak için Notes'u yeniden başlatın."
            }
            Language::German => {
                "Update v{0} installiert. Starten Sie Notes neu, um es zu verwenden."
            }
        },
        TextKey::StatusUpdateDownloadedTo => match lang {
            Language::English => "Update v{0} downloaded to {1}",
            Language::Turkish => "Güncelleme v{0} şuraya indirildi: {1}",
            Language::German => "Update v{0} heruntergeladen nach {1}",
        },
        TextKey::StatusUpdateInstallerStarted => match lang {
            Language::English => "Update v{0} installer started. Notes will quit so it can finish.",
            Language::Turkish => {
                "Güncelleme v{0} yükleyicisi başlatıldı. Tamamlanabilmesi için Notes kapanacak."
            }
            Language::German => {
                "Update v{0}-Installer gestartet. Notes wird beendet, damit er fertigstellen kann."
            }
        },
        TextKey::StatusUpdateInstallFailed => match lang {
            Language::English => "Could not install update: {0}",
            Language::Turkish => "Güncelleme kurulamadı: {0}",
            Language::German => "Update konnte nicht installiert werden: {0}",
        },
        TextKey::StatusNoUpdateToInstall => match lang {
            Language::English => "No update is available to install",
            Language::Turkish => "Kurulacak güncelleme yok",
            Language::German => "Kein Update zur Installation verfügbar",
        },
    }
}

/// Formats a translated template, replacing `{0}`, `{1}`, … with `args`.
///
/// Missing arguments leave the corresponding placeholder intact instead of
/// panicking.
pub fn tr_args(lang: Language, key: TextKey, args: &[&str]) -> String {
    let template = tr(lang, key);
    let bytes = template.as_bytes();
    let mut output = String::with_capacity(template.len());
    let mut index = 0;
    while index < template.len() {
        if bytes[index] == b'{'
            && let Some(close_offset) = template[index + 1..].find('}')
        {
            let end = index + 1 + close_offset;
            let inner = &template[index + 1..end];
            if !inner.is_empty() && inner.bytes().all(|byte| byte.is_ascii_digit()) {
                let arg_index = inner.parse::<usize>().unwrap_or(usize::MAX);
                if let Some(arg) = args.get(arg_index) {
                    output.push_str(arg);
                } else {
                    output.push_str(&template[index..=end]);
                }
                index = end + 1;
                continue;
            }
        }
        let Some(ch) = template[index..].chars().next() else {
            break;
        };
        output.push(ch);
        index += ch.len_utf8();
    }
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_KEYS: &[TextKey] = &[
        TextKey::AppTitle,
        TextKey::WelcomeTagline,
        TextKey::OpenFolder,
        TextKey::ToggleTheme,
        TextKey::ToggleSidebar,
        TextKey::TogglePreview,
        TextKey::OpenFolderFirst,
        TextKey::OpenFolderToBrowse,
        TextKey::OpenFolderToSearch,
        TextKey::OpenFolderBeforeOpening,
        TextKey::NoFolderOpen,
        TextKey::NoFolderIsOpen,
        TextKey::StatusLink,
        TextKey::StatusOpened,
        TextKey::StatusLastFolderNotFound,
        TextKey::StatusTheme,
        TextKey::ThemeLight,
        TextKey::ThemeDark,
        TextKey::SidebarOn,
        TextKey::SidebarOff,
        TextKey::PreviewOn,
        TextKey::PreviewOff,
        TextKey::StatusHints,
        TextKey::StatusError,
        TextKey::StatusNoFileOpen,
        TextKey::NoFileIsOpen,
        TextKey::CannotEdit,
        TextKey::SavedFile,
        TextKey::CouldNotSave,
        TextKey::FileIsReadOnly,
        TextKey::FileNoLongerExists,
        TextKey::ClosedWithoutSaving,
        TextKey::SavedAndClosedOne,
        TextKey::SavedAndClosedMany,
        TextKey::ClosedOneWithoutSaving,
        TextKey::ClosedManyWithoutSaving,
        TextKey::ClosedOne,
        TextKey::ClosedMany,
        TextKey::PreviewShown,
        TextKey::PreviewHidden,
        TextKey::CouldNotSaveConfig,
        TextKey::ConfigDirUnavailable,
        TextKey::CouldNotOpenFolderPicker,
        TextKey::FolderPickerClosed,
        TextKey::CouldNotListFiles,
        TextKey::OpenedReadOnly,
        TextKey::CouldNotParseFile,
        TextKey::SearchFailed,
        TextKey::FileNotText,
        TextKey::FileTooLarge,
        TextKey::FileOutsideWorkspace,
        TextKey::CouldNotOpen,
        TextKey::PdfPreviewRequires,
        TextKey::PdfCouldNotLoad,
        TextKey::Search,
        TextKey::SearchTypeToSearch,
        TextKey::Searching,
        TextKey::NoResults,
        TextKey::OneResult,
        TextKey::NResults,
        TextKey::Open,
        TextKey::Toggle,
        TextKey::NewFile,
        TextKey::NewFolder,
        TextKey::Rename,
        TextKey::Duplicate,
        TextKey::CopyPath,
        TextKey::CopyName,
        TextKey::CopyPaths,
        TextKey::Refresh,
        TextKey::RevealInFileManager,
        TextKey::Delete,
        TextKey::DeleteNItems,
        TextKey::Close,
        TextKey::CloseOthers,
        TextKey::CloseAll,
        TextKey::Cut,
        TextKey::Copy,
        TextKey::Paste,
        TextKey::SelectAll,
        TextKey::TreeEmpty,
        TextKey::SelectSingleToRename,
        TextKey::SelectToRename,
        TextKey::CannotRenameRoot,
        TextKey::SelectToDelete,
        TextKey::CannotDeleteRoot,
        TextKey::NameCannotBeEmpty,
        TextKey::Created,
        TextKey::CouldNotCreate,
        TextKey::CreatedFolder,
        TextKey::CouldNotCreateFolder,
        TextKey::RenamedTo,
        TextKey::CouldNotRename,
        TextKey::CouldNotDelete,
        TextKey::DeletedOneItem,
        TextKey::DeletedItem,
        TextKey::DeletedNItems,
        TextKey::DuplicatedAs,
        TextKey::DuplicatedNItems,
        TextKey::CouldNotDuplicate,
        TextKey::CopiedPath,
        TextKey::CopiedName,
        TextKey::CopiedPaths,
        TextKey::Refreshed,
        TextKey::Revealed,
        TextKey::CouldNotReveal,
        TextKey::CouldNotBuildReveal,
        TextKey::CouldNotReadFolder,
        TextKey::CouldNotRefreshFolder,
        TextKey::CouldNotOpenFolderItem,
        TextKey::PaletteGoTo,
        TextKey::NoMatches,
        TextKey::PaletteCommandDetail,
        TextKey::CommandSetLanguage,
        TextKey::StatusLanguage,
        TextKey::NewFileRootMsg,
        TextKey::NewFileInMsg,
        TextKey::NewFolderRootMsg,
        TextKey::NewFolderInMsg,
        TextKey::RenameMsg,
        TextKey::DeleteItemConfirm,
        TextKey::DeleteNSelectedConfirm,
        TextKey::UnsavedChangesTitle,
        TextKey::UnsavedCloseMsg,
        TextKey::UnsavedBulkOneMsg,
        TextKey::UnsavedBulkManyMsg,
        TextKey::UnsavedQuitMsg,
        TextKey::Cancel,
        TextKey::Create,
        TextKey::Save,
        TextKey::DontSave,
        TextKey::DiscardAll,
        TextKey::SaveAll,
        TextKey::FormatBold,
        TextKey::FormatItalic,
        TextKey::FormatStrikethrough,
        TextKey::FormatInlineCode,
        TextKey::FormatHeading1,
        TextKey::FormatHeading2,
        TextKey::FormatHeading3,
        TextKey::FormatBulletList,
        TextKey::FormatNumberedList,
        TextKey::FormatTaskList,
        TextKey::FormatQuote,
        TextKey::FormatCodeBlock,
        TextKey::FormatLink,
        TextKey::ToolbarBold,
        TextKey::ToolbarItalic,
        TextKey::ToolbarStrikethrough,
        TextKey::ToolbarInlineCode,
        TextKey::FileKindMarkdown,
        TextKey::FileKindHtml,
        TextKey::FileKindPdf,
        TextKey::FileKindPlain,
        TextKey::FileKindDocx,
        TextKey::FileKindXlsx,
        TextKey::FileKindPptx,
        TextKey::FileKindCsv,
        TextKey::PreviewError,
        TextKey::NothingToPreview,
        TextKey::PreviewPlaceholder,
        TextKey::PreviewImageFallback,
        TextKey::PreviewImageAltFallback,
        TextKey::PdfDpiLabel,
        TextKey::PdfStatusPage,
        TextKey::PdfPageLabel,
        TextKey::PdfPageEmpty,
        TextKey::PdfPrev,
        TextKey::PdfNext,
        TextKey::PdfCouldNotDisplay,
        TextKey::PdfLoadingPage,
        TextKey::PdfLoading,
        TextKey::PdfNoPdfOpen,
        TextKey::PdfCouldNotDisplayRendered,
        TextKey::PdfNoPageRendered,
        TextKey::StatusCursorSuffix,
        TextKey::StatusReadOnlySuffix,
        TextKey::StatusModifiedSuffix,
        TextKey::PlaceholderEditorUnavailable,
        TextKey::PlaceholderHtmlUnavailable,
        TextKey::PlaceholderPdfUnavailable,
        TextKey::PlaceholderOfficeUnavailable,
        TextKey::PdfRotateLeft,
        TextKey::PdfRotateRight,
        TextKey::PdfMoveUp,
        TextKey::PdfMoveDown,
        TextKey::PdfInsertBlank,
        TextKey::PdfDeletePage,
        TextKey::PdfMerge,
        TextKey::PdfToolSelect,
        TextKey::PdfToolBox,
        TextKey::PdfToolHighlight,
        TextKey::PdfToolInk,
        TextKey::PdfToolNote,
        TextKey::PdfToolText,
        TextKey::PdfStatusRotated,
        TextKey::PdfStatusMoved,
        TextKey::PdfStatusInserted,
        TextKey::PdfStatusDeleted,
        TextKey::PdfStatusMerged,
        TextKey::PdfStatusAnnotationAdded,
        TextKey::PdfStatusNoteAdded,
        TextKey::PdfStatusTextAdded,
        TextKey::PdfStatusTextMoved,
        TextKey::PdfStatusTextRemoved,
        TextKey::PdfDeleteText,
        TextKey::PdfEditFailed,
        TextKey::PdfMergeToolMissing,
        TextKey::PdfDeleteConfirmTitle,
        TextKey::PdfDeleteConfirmMsg,
        TextKey::PdfNoteTitle,
        TextKey::PdfNotePrompt,
        TextKey::PdfTextTitle,
        TextKey::PdfTextPrompt,
        TextKey::AddButton,
        TextKey::StatusReloadedFromDisk,
        TextKey::FileChangedConflict,
        TextKey::FileRemovedOnDisk,
        TextKey::FileReloadFailed,
        TextKey::FileWatcherUnavailable,
        TextKey::PdfMergePickerFailed,
        TextKey::PdfMergePickerClosed,
        TextKey::ExportPdf,
        TextKey::ExportDocx,
        TextKey::ExportPptx,
        TextKey::ExportXlsx,
        TextKey::ExportCsv,
        TextKey::CommandExportActivePdf,
        TextKey::CommandExportActiveDocx,
        TextKey::CommandExportActivePptx,
        TextKey::CommandExportActiveXlsx,
        TextKey::CommandExportActiveCsv,
        TextKey::ExportedTo,
        TextKey::ExportFailed,
        TextKey::ExportUnsupported,
        TextKey::ExportDocxFailed,
        TextKey::ExportDocxUnsupported,
        TextKey::ExportPptxFailed,
        TextKey::ExportPptxUnsupported,
        TextKey::ExportXlsxFailed,
        TextKey::ExportXlsxUnsupported,
        TextKey::ExportCsvFailed,
        TextKey::ExportCsvUnsupported,
        TextKey::CommandSyncConfigure,
        TextKey::CommandSyncNow,
        TextKey::CommandSyncStatus,
        TextKey::SyncConfigureTitle,
        TextKey::SyncConfigureMessage,
        TextKey::SyncRemoteEmpty,
        TextKey::SyncRemoteHasCredentials,
        TextKey::SyncConfiguring,
        TextKey::SyncRemoteConfigured,
        TextKey::SyncConfigureFailed,
        TextKey::SyncNotConfigured,
        TextKey::SyncComplete,
        TextKey::SyncNothingToSync,
        TextKey::SyncFailed,
        TextKey::SyncStatusNotRepo,
        TextKey::SyncStatusNotConfigured,
        TextKey::SyncStatusFailed,
        TextKey::SyncStatusSummary,
        TextKey::SyncRepoLabel,
        TextKey::SyncDirtyYes,
        TextKey::SyncDirtyNo,
        TextKey::CommandCheckForUpdates,
        TextKey::CommandInstallUpdate,
        TextKey::StatusCheckingForUpdates,
        TextKey::StatusUpdateUpToDate,
        TextKey::StatusUpdateAvailable,
        TextKey::StatusUpdateCheckFailed,
        TextKey::StatusUpdateDownloading,
        TextKey::StatusUpdateInstalledRestart,
        TextKey::StatusUpdateDownloadedTo,
        TextKey::StatusUpdateInstallerStarted,
        TextKey::StatusUpdateInstallFailed,
        TextKey::StatusNoUpdateToInstall,
    ];

    fn placeholders(text: &str) -> Vec<String> {
        let mut found = Vec::new();
        let mut rest = text;
        while let Some(open) = rest.find('{') {
            let after_open = &rest[open + 1..];
            let Some(close) = after_open.find('}') else {
                break;
            };
            let inner = &after_open[..close];
            if !inner.is_empty() && inner.bytes().all(|byte| byte.is_ascii_digit()) {
                found.push(inner.to_string());
            }
            rest = &after_open[close + 1..];
        }
        found.sort();
        found
    }

    #[test]
    fn language_codes_names_and_cycle_round_trip() {
        for language in [Language::English, Language::Turkish, Language::German] {
            assert_eq!(Language::from_code(language.code()), Some(language));
            assert_eq!(
                Language::from_code(&language.code().to_uppercase()),
                Some(language)
            );
            assert!(!language.display_name().is_empty());
        }
        assert_eq!(Language::English.next(), Language::Turkish);
        assert_eq!(Language::Turkish.next(), Language::German);
        assert_eq!(Language::German.next(), Language::English);
        assert_eq!(Language::from_code("fr"), None);
        assert_eq!(Language::from_code(""), None);
    }

    #[test]
    fn every_key_has_non_empty_text_and_matching_placeholders() {
        for &key in ALL_KEYS {
            let english = tr(Language::English, key);
            let turkish = tr(Language::Turkish, key);
            let german = tr(Language::German, key);
            assert!(!english.trim().is_empty(), "empty English for {key:?}");
            assert!(!turkish.trim().is_empty(), "empty Turkish for {key:?}");
            assert!(!german.trim().is_empty(), "empty German for {key:?}");
            let english_placeholders = placeholders(english);
            assert_eq!(
                placeholders(turkish),
                english_placeholders,
                "Turkish placeholders for {key:?}"
            );
            assert_eq!(
                placeholders(german),
                english_placeholders,
                "German placeholders for {key:?}"
            );
        }
    }

    #[test]
    fn translations_cover_required_terminology() {
        assert_eq!(tr(Language::Turkish, TextKey::Save), "Kaydet");
        assert_eq!(tr(Language::Turkish, TextKey::NewFile), "Yeni Dosya");
        assert_eq!(tr(Language::Turkish, TextKey::NewFolder), "Yeni Klasör");
        assert_eq!(tr(Language::Turkish, TextKey::Search), "Ara");
        assert_eq!(tr(Language::Turkish, TextKey::StatusTheme), "Tema: {0}");
        assert_eq!(
            tr(Language::Turkish, TextKey::RevealInFileManager),
            "Klasörde Göster"
        );
        assert_eq!(tr(Language::German, TextKey::Save), "Speichern");
        assert_eq!(tr(Language::German, TextKey::NewFile), "Neue Datei");
        assert_eq!(tr(Language::German, TextKey::NewFolder), "Neuer Ordner");
        assert_eq!(tr(Language::German, TextKey::Search), "Suchen");
        assert_eq!(
            tr(Language::German, TextKey::RevealInFileManager),
            "Im Dateimanager anzeigen"
        );
        assert_eq!(
            tr(Language::English, TextKey::CommandSyncNow),
            "Sync: Sync Now"
        );
        assert_eq!(
            tr(Language::Turkish, TextKey::SyncComplete),
            "Eşitleme tamamlandı"
        );
        assert_eq!(
            tr(Language::German, TextKey::SyncStatusNotRepo),
            "Kein Git-Repository"
        );
    }

    #[test]
    fn tr_args_substitutes_and_keeps_missing_placeholders() {
        assert_eq!(
            tr_args(Language::English, TextKey::SavedFile, &["note.md"]),
            "Saved note.md"
        );
        assert_eq!(
            tr_args(Language::Turkish, TextKey::SavedFile, &["note.md"]),
            "note.md kaydedildi"
        );
        assert_eq!(
            tr_args(
                Language::German,
                TextKey::CouldNotSave,
                &["note.md", "denied"]
            ),
            "note.md konnte nicht gespeichert werden: denied"
        );
        assert_eq!(
            tr_args(Language::English, TextKey::CouldNotSave, &["note.md"]),
            "Could not save note.md: {1}"
        );
        assert_eq!(
            tr_args(Language::English, TextKey::StatusHints, &["Ctrl+"]),
            "Ctrl+B {1} · Ctrl+E {2}"
        );
        assert_eq!(
            tr_args(Language::English, TextKey::SavedFile, &[]),
            "Saved {0}"
        );
    }
}
