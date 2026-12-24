//! Persistent application configuration stored as a tiny JSON document.
//!
//! The format is intentionally limited to:
//! `{"theme":"dark","language":"en","last_folder":"/path/to/notes","sync_remote":"https://host/repo.git","sync_branch":"main","sidebar_width":240,"preview_ratio":0.5,"update_check_on_startup":true}`
//! so the app can avoid pulling in a serialization dependency. `sync_remote`
//! and `sync_branch` are optional Git sync settings (never credentials);
//! `update_check_on_startup` controls the single optional startup request to
//! the public GitHub Releases API and defaults to `true` when absent.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::i18n::{Language, TextKey, tr};
use crate::theme::ThemeKind;

pub const DEFAULT_SIDEBAR_WIDTH: f32 = 240.0;
pub const MIN_SIDEBAR_WIDTH: f32 = 140.0;
pub const MAX_SIDEBAR_WIDTH: f32 = 600.0;
pub const DEFAULT_PREVIEW_RATIO: f32 = 0.5;
pub const MIN_PREVIEW_RATIO: f32 = 0.15;
pub const MAX_PREVIEW_RATIO: f32 = 0.85;

/// Clamps a sidebar width to the supported range, falling back to the default
/// for non-finite values.
pub fn clamp_sidebar_width(width: f32) -> f32 {
    if !width.is_finite() {
        DEFAULT_SIDEBAR_WIDTH
    } else {
        width.clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH)
    }
}

/// Clamps an editor/preview split ratio to the supported range, falling back to
/// the default for non-finite values.
pub fn clamp_preview_ratio(ratio: f32) -> f32 {
    if !ratio.is_finite() {
        DEFAULT_PREVIEW_RATIO
    } else {
        ratio.clamp(MIN_PREVIEW_RATIO, MAX_PREVIEW_RATIO)
    }
}

/// User preferences persisted between sessions.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub theme: ThemeKind,
    pub language: Language,
    pub last_folder: Option<PathBuf>,
    /// Optional Git remote URL or local path for explicit workspace sync.
    pub sync_remote: Option<String>,
    /// Optional branch to sync; `None` uses the repository's current branch.
    pub sync_branch: Option<String>,
    pub sidebar_width: f32,
    pub preview_ratio: f32,
    /// Whether to check public GitHub Releases for a newer version on startup.
    pub update_check_on_startup: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: ThemeKind::Dark,
            language: Language::English,
            last_folder: None,
            sync_remote: None,
            sync_branch: None,
            sidebar_width: DEFAULT_SIDEBAR_WIDTH,
            preview_ratio: DEFAULT_PREVIEW_RATIO,
            update_check_on_startup: true,
        }
    }
}

impl Config {
    /// Loads the config from the platform default location, falling back to defaults.
    pub fn load() -> Self {
        match Self::default_path() {
            Some(path) => Self::load_from(&path),
            None => Self::default(),
        }
    }

    /// Loads a config file. Missing, unreadable, or malformed files yield defaults.
    pub fn load_from(path: &Path) -> Self {
        let Ok(contents) = fs::read_to_string(path) else {
            return Self::default();
        };
        Self::from_json(&contents).unwrap_or_default()
    }

    /// Saves the config to the platform default location.
    pub fn save(&self) -> io::Result<()> {
        let path = Self::default_path().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                tr(self.language, TextKey::ConfigDirUnavailable),
            )
        })?;
        self.save_to(&path)
    }

    /// Saves the config to an explicit path, creating parent directories as needed.
    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, self.to_json())
    }

    /// Returns the platform config path:
    /// - Unix: `$XDG_CONFIG_HOME/notes/config.json`, else `$HOME/.config/notes/config.json`
    /// - Windows: `%APPDATA%/notes/config.json`
    pub fn default_path() -> Option<PathBuf> {
        #[cfg(windows)]
        {
            let base = env::var_os("APPDATA").filter(|value| !value.is_empty())?;
            Some(PathBuf::from(base).join("notes").join("config.json"))
        }

        #[cfg(not(windows))]
        {
            let base = env::var_os("XDG_CONFIG_HOME")
                .filter(|value| !value.is_empty())
                .map(PathBuf::from)
                .or_else(|| {
                    env::var_os("HOME")
                        .filter(|value| !value.is_empty())
                        .map(|home| PathBuf::from(home).join(".config"))
                })?;
            Some(base.join("notes").join("config.json"))
        }
    }

    /// Serializes the config to JSON.
    pub fn to_json(&self) -> String {
        let mut output = String::from("{\"theme\":\"");
        output.push_str(self.theme.as_str());
        output.push('"');
        output.push_str(",\"language\":\"");
        output.push_str(self.language.code());
        output.push('"');
        if let Some(folder) = &self.last_folder {
            output.push_str(",\"last_folder\":\"");
            let folder = folder.to_string_lossy();
            output.push_str(&escape_json_string(folder.as_ref()));
            output.push('"');
        }
        if let Some(remote) = &self.sync_remote
            && !remote.trim().is_empty()
        {
            output.push_str(",\"sync_remote\":\"");
            output.push_str(&escape_json_string(remote));
            output.push('"');
        }
        if let Some(branch) = &self.sync_branch
            && !branch.trim().is_empty()
        {
            output.push_str(",\"sync_branch\":\"");
            output.push_str(&escape_json_string(branch));
            output.push('"');
        }
        output.push_str(&format!(
            ",\"sidebar_width\":{},\"preview_ratio\":{},\"update_check_on_startup\":{}",
            clamp_sidebar_width(self.sidebar_width),
            clamp_preview_ratio(self.preview_ratio),
            if self.update_check_on_startup {
                "true"
            } else {
                "false"
            }
        ));
        output.push_str("}\n");
        output
    }

    /// Parses a config from JSON, returning `None` when the document is malformed.
    pub fn from_json(json: &str) -> Option<Self> {
        let mut reader = JsonReader::new(json);
        reader.skip_whitespace();
        reader.expect(b'{')?;
        reader.skip_whitespace();

        let mut config = Self::default();
        if reader.peek() == Some(b'}') {
            reader.pos += 1;
            reader.skip_whitespace();
            return reader.peek().is_none().then_some(config);
        }

        loop {
            reader.skip_whitespace();
            let key = reader.parse_string()?;
            reader.skip_whitespace();
            reader.expect(b':')?;
            reader.skip_whitespace();

            match key.as_str() {
                "theme" => {
                    let value = reader.parse_string()?;
                    config.theme = ThemeKind::parse(&value)?;
                }
                "language" => {
                    if reader.peek() == Some(b'"') {
                        let value = reader.parse_string()?;
                        config.language = Language::from_code(&value).unwrap_or(Language::English);
                    } else {
                        reader.skip_value(0)?;
                    }
                }
                "last_folder" => {
                    if reader.peek() == Some(b'"') {
                        let value = reader.parse_string()?;
                        config.last_folder = Some(PathBuf::from(value));
                    } else if reader.try_consume(b"null") {
                        config.last_folder = None;
                    } else {
                        return None;
                    }
                }
                "sync_remote" => {
                    if reader.peek() == Some(b'"') {
                        let value = reader.parse_string()?;
                        config.sync_remote =
                            (!value.trim().is_empty()).then_some(value.trim().to_string());
                    } else {
                        reader.skip_value(0)?;
                        config.sync_remote = None;
                    }
                }
                "sync_branch" => {
                    if reader.peek() == Some(b'"') {
                        let value = reader.parse_string()?;
                        config.sync_branch =
                            (!value.trim().is_empty()).then_some(value.trim().to_string());
                    } else {
                        reader.skip_value(0)?;
                        config.sync_branch = None;
                    }
                }
                "sidebar_width" => {
                    let value = reader.parse_number()?;
                    config.sidebar_width = clamp_sidebar_width(value);
                }
                "preview_ratio" => {
                    let value = reader.parse_number()?;
                    config.preview_ratio = clamp_preview_ratio(value);
                }
                "update_check_on_startup" => {
                    if reader.try_consume(b"true") {
                        config.update_check_on_startup = true;
                    } else if reader.try_consume(b"false") {
                        config.update_check_on_startup = false;
                    } else {
                        reader.skip_value(0)?;
                        config.update_check_on_startup = true;
                    }
                }
                _ => reader.skip_value(0)?,
            }

            reader.skip_whitespace();
            match reader.bump() {
                Some(b',') => continue,
                Some(b'}') => break,
                _ => return None,
            }
        }

        reader.skip_whitespace();
        reader.peek().is_none().then_some(config)
    }
}

fn escape_json_string(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            '\u{08}' => escaped.push_str("\\b"),
            '\u{0c}' => escaped.push_str("\\f"),
            ch if ch <= '\u{1f}' => escaped.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => escaped.push(ch),
        }
    }
    escaped
}

struct JsonReader<'a> {
    input: &'a [u8],
    pos: usize,
}

impl<'a> JsonReader<'a> {
    fn new(input: &'a str) -> Self {
        Self {
            input: input.as_bytes(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.input.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let byte = self.peek()?;
        self.pos += 1;
        Some(byte)
    }

    fn skip_whitespace(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn expect(&mut self, byte: u8) -> Option<()> {
        (self.bump() == Some(byte)).then_some(())
    }

    fn try_consume(&mut self, literal: &[u8]) -> bool {
        if self.input[self.pos..].starts_with(literal) {
            self.pos += literal.len();
            true
        } else {
            false
        }
    }

    fn parse_string(&mut self) -> Option<String> {
        if self.bump() != Some(b'"') {
            return None;
        }
        let mut output = Vec::new();
        loop {
            match self.bump()? {
                b'"' => break,
                b'\\' => {
                    let escape = self.bump()?;
                    match escape {
                        b'"' => output.push(b'"'),
                        b'\\' => output.push(b'\\'),
                        b'/' => output.push(b'/'),
                        b'b' => output.push(0x08),
                        b'f' => output.push(0x0c),
                        b'n' => output.push(b'\n'),
                        b'r' => output.push(b'\r'),
                        b't' => output.push(b'\t'),
                        b'u' => {
                            let first = self.parse_hex4()?;
                            let code = if (0xd800..=0xdbff).contains(&first) {
                                if self.bump() != Some(b'\\') || self.bump() != Some(b'u') {
                                    return None;
                                }
                                let second = self.parse_hex4()?;
                                if !(0xdc00..=0xdfff).contains(&second) {
                                    return None;
                                }
                                0x1_0000
                                    + (((first as u32 - 0xd800) << 10) | (second as u32 - 0xdc00))
                            } else if (0xdc00..=0xdfff).contains(&first) {
                                return None;
                            } else {
                                first as u32
                            };
                            let ch = char::from_u32(code)?;
                            let mut buffer = [0u8; 4];
                            output.extend_from_slice(ch.encode_utf8(&mut buffer).as_bytes());
                        }
                        _ => return None,
                    }
                }
                byte @ 0x00..=0x1f => {
                    let _ = byte;
                    return None;
                }
                byte => output.push(byte),
            }
        }
        String::from_utf8(output).ok()
    }

    fn parse_hex4(&mut self) -> Option<u16> {
        let mut value = 0u16;
        for _ in 0..4 {
            let byte = self.bump()?;
            let digit = match byte {
                b'0'..=b'9' => (byte - b'0') as u16,
                b'a'..=b'f' => (byte - b'a' + 10) as u16,
                b'A'..=b'F' => (byte - b'A' + 10) as u16,
                _ => return None,
            };
            value = value.checked_mul(16)?.checked_add(digit)?;
        }
        Some(value)
    }

    fn parse_number(&mut self) -> Option<f32> {
        let start = self.pos;
        if !matches!(self.peek(), Some(b'-' | b'0'..=b'9')) {
            return None;
        }
        while matches!(
            self.peek(),
            Some(b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
        ) {
            self.pos += 1;
        }
        let text = std::str::from_utf8(&self.input[start..self.pos]).ok()?;
        let value = text.parse::<f32>().ok()?;
        value.is_finite().then_some(value)
    }

    fn skip_value(&mut self, depth: usize) -> Option<()> {
        if depth > 32 {
            return None;
        }
        self.skip_whitespace();
        match self.peek()? {
            b'"' => {
                self.parse_string()?;
                Some(())
            }
            b'{' => {
                self.pos += 1;
                self.skip_whitespace();
                if self.peek() == Some(b'}') {
                    self.pos += 1;
                    return Some(());
                }
                loop {
                    self.skip_whitespace();
                    self.parse_string()?;
                    self.skip_whitespace();
                    self.expect(b':')?;
                    self.skip_value(depth + 1)?;
                    self.skip_whitespace();
                    match self.bump()? {
                        b',' => continue,
                        b'}' => return Some(()),
                        _ => return None,
                    }
                }
            }
            b'[' => {
                self.pos += 1;
                self.skip_whitespace();
                if self.peek() == Some(b']') {
                    self.pos += 1;
                    return Some(());
                }
                loop {
                    self.skip_value(depth + 1)?;
                    self.skip_whitespace();
                    match self.bump()? {
                        b',' => continue,
                        b']' => return Some(()),
                        _ => return None,
                    }
                }
            }
            b't' => self.try_consume(b"true").then_some(()),
            b'f' => self.try_consume(b"false").then_some(()),
            b'n' => self.try_consume(b"null").then_some(()),
            b'-' | b'0'..=b'9' => {
                let start = self.pos;
                while matches!(
                    self.peek(),
                    Some(b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
                ) {
                    self.pos += 1;
                }
                (self.pos > start).then_some(())
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_config_path(label: &str) -> PathBuf {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        env::temp_dir()
            .join(format!(
                "notes-config-{}-{}-{}",
                std::process::id(),
                label,
                id
            ))
            .join("config.json")
    }

    #[test]
    fn json_round_trips_theme_folder_and_layout() {
        let config = Config {
            theme: ThemeKind::Light,
            language: Language::Turkish,
            last_folder: Some(PathBuf::from("/tmp/my notes")),
            sidebar_width: 321.5,
            preview_ratio: 0.65,
            ..Config::default()
        };
        let json = config.to_json();
        assert_eq!(
            json.trim(),
            r#"{"theme":"light","language":"tr","last_folder":"/tmp/my notes","sidebar_width":321.5,"preview_ratio":0.65,"update_check_on_startup":true}"#
        );
        assert_eq!(Config::from_json(&json), Some(config));
    }

    #[test]
    fn json_round_trips_without_folder() {
        let config = Config {
            theme: ThemeKind::Dark,
            last_folder: None,
            ..Config::default()
        };
        let json = config.to_json();
        assert_eq!(
            json.trim(),
            r#"{"theme":"dark","language":"en","sidebar_width":240,"preview_ratio":0.5,"update_check_on_startup":true}"#
        );
        assert_eq!(Config::from_json(&json), Some(config));
    }

    #[test]
    fn json_round_trips_escaped_characters() {
        let folder = "/tmp/a\"b\\c\n\t\u{1f600}";
        let config = Config {
            theme: ThemeKind::Dark,
            last_folder: Some(PathBuf::from(folder)),
            ..Config::default()
        };
        let json = config.to_json();
        assert_eq!(Config::from_json(&json), Some(config));
        assert_eq!(
            Config::from_json(r#"{"theme":"light","last_folder":null}"#),
            Some(Config {
                theme: ThemeKind::Light,
                last_folder: None,
                ..Config::default()
            })
        );
        assert_eq!(
            Config::from_json(r#"{"last_folder":"/x","theme":"dark","future":[1,{"a":true}]}"#),
            Some(Config {
                theme: ThemeKind::Dark,
                last_folder: Some(PathBuf::from("/x")),
                ..Config::default()
            })
        );
    }

    #[test]
    fn malformed_json_falls_back_to_defaults() {
        for bad in [
            "",
            "not json",
            "{",
            "{} trailing",
            r#"{"theme":}"#,
            r#"{"theme":"blue"}"#,
            r#"{"theme":"light","last_folder":42}"#,
            r#"{"theme":"light","last_folder":"unterminated}"#,
            r#"{"theme":"dark","sidebar_width":"wide"}"#,
            r#"{"theme":"dark","preview_ratio":true}"#,
            r#"{"theme":"dark","sidebar_width":12abc}"#,
            r#"{"theme":"dark","preview_ratio":}"#,
        ] {
            assert_eq!(Config::from_json(bad), None, "input: {bad:?}");
            assert_eq!(
                Config::load_from(Path::new("/definitely/missing/config.json")),
                Config::default()
            );
        }
    }

    #[test]
    fn file_round_trip_and_malformed_file_fallback() {
        let path = temp_config_path("roundtrip");
        let config = Config {
            theme: ThemeKind::Light,
            language: Language::German,
            last_folder: Some(PathBuf::from("/home/user/notes")),
            sidebar_width: 410.0,
            preview_ratio: 0.7,
            ..Config::default()
        };
        config.save_to(&path).unwrap();
        assert_eq!(Config::load_from(&path), config);

        fs::write(&path, "garbage {{{").unwrap();
        assert_eq!(Config::load_from(&path), Config::default());

        if let Some(dir) = path.parent() {
            let _ = fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn defaults_use_dark_theme_and_layout_defaults() {
        let config = Config::default();
        assert_eq!(config.theme, ThemeKind::Dark);
        assert_eq!(config.last_folder, None);
        assert_eq!(config.language, Language::English);
        assert_eq!(config.sidebar_width, DEFAULT_SIDEBAR_WIDTH);
        assert_eq!(config.preview_ratio, DEFAULT_PREVIEW_RATIO);
    }

    #[test]
    fn language_round_trips_and_malformed_values_fall_back_to_english() {
        for language in [Language::English, Language::Turkish, Language::German] {
            let config = Config {
                language,
                ..Config::default()
            };
            assert_eq!(Config::from_json(&config.to_json()), Some(config));
        }
        assert_eq!(
            Config::from_json(r#"{"theme":"light","language":"fr","last_folder":"/x"}"#),
            Some(Config {
                theme: ThemeKind::Light,
                language: Language::English,
                last_folder: Some(PathBuf::from("/x")),
                ..Config::default()
            })
        );
        assert_eq!(
            Config::from_json(r#"{"theme":"dark","language":42}"#),
            Some(Config::default())
        );
        assert_eq!(
            Config::from_json(r#"{"theme":"light","last_folder":"/x"}"#),
            Some(Config {
                theme: ThemeKind::Light,
                language: Language::English,
                last_folder: Some(PathBuf::from("/x")),
                ..Config::default()
            })
        );
    }

    #[test]
    fn layout_values_are_clamped_on_load_and_in_to_json() {
        let low =
            Config::from_json(r#"{"theme":"dark","sidebar_width":1,"preview_ratio":-2}"#).unwrap();
        assert_eq!(low.sidebar_width, MIN_SIDEBAR_WIDTH);
        assert_eq!(low.preview_ratio, MIN_PREVIEW_RATIO);

        let high = Config::from_json(r#"{"theme":"dark","sidebar_width":9999,"preview_ratio":5}"#)
            .unwrap();
        assert_eq!(high.sidebar_width, MAX_SIDEBAR_WIDTH);
        assert_eq!(high.preview_ratio, MAX_PREVIEW_RATIO);

        let config = Config {
            sidebar_width: 10_000.0,
            preview_ratio: -10.0,
            ..Config::default()
        };
        assert_eq!(
            Config::from_json(&config.to_json()),
            Some(Config {
                sidebar_width: MAX_SIDEBAR_WIDTH,
                preview_ratio: MIN_PREVIEW_RATIO,
                ..Config::default()
            })
        );
    }

    #[test]
    fn sync_fields_round_trip_and_malformed_values_become_none() {
        let config = Config {
            sync_remote: Some("git@github.com:org/notes.git".to_string()),
            sync_branch: Some("main".to_string()),
            ..Config::default()
        };
        let json = config.to_json();
        assert!(json.contains("\"sync_remote\":\"git@github.com:org/notes.git\""));
        assert!(json.contains("\"sync_branch\":\"main\""));
        assert_eq!(Config::from_json(&json), Some(config));

        let remote_only = Config {
            sync_remote: Some("https://example.com/notes.git".to_string()),
            ..Config::default()
        };
        let json = remote_only.to_json();
        assert!(json.contains("\"sync_remote\":\"https://example.com/notes.git\""));
        assert!(!json.contains("sync_branch"));
        assert_eq!(Config::from_json(&json), Some(remote_only));

        let branch_only = Config {
            sync_branch: Some("dev".to_string()),
            ..Config::default()
        };
        let json = branch_only.to_json();
        assert!(!json.contains("sync_remote"));
        assert_eq!(Config::from_json(&json), Some(branch_only));

        let defaults = Config::from_json(r#"{"theme":"dark"}"#).unwrap();
        assert_eq!(defaults.sync_remote, None);
        assert_eq!(defaults.sync_branch, None);

        let malformed = Config::from_json(
            r#"{"theme":"light","sync_remote":42,"sync_branch":true,"language":"tr"}"#,
        )
        .unwrap();
        assert_eq!(malformed.theme, ThemeKind::Light);
        assert_eq!(malformed.language, Language::Turkish);
        assert_eq!(malformed.sync_remote, None);
        assert_eq!(malformed.sync_branch, None);

        let nulls = Config::from_json(r#"{"sync_remote":null,"sync_branch":null}"#).unwrap();
        assert_eq!(nulls.sync_remote, None);
        assert_eq!(nulls.sync_branch, None);

        let blanks = Config::from_json(r#"{"sync_remote":"   ","sync_branch":""}"#).unwrap();
        assert_eq!(blanks.sync_remote, None);
        assert_eq!(blanks.sync_branch, None);

        let escaped = Config {
            sync_remote: Some("https://example.com/a\"b\\c".to_string()),
            ..Config::default()
        };
        assert_eq!(Config::from_json(&escaped.to_json()), Some(escaped));
    }

    #[test]
    fn update_check_preference_round_trips_and_defaults_true() {
        let disabled = Config {
            update_check_on_startup: false,
            ..Config::default()
        };
        let json = disabled.to_json();
        assert!(json.contains("\"update_check_on_startup\":false"));
        assert_eq!(Config::from_json(&json), Some(disabled));

        let missing = Config::from_json(r#"{"theme":"light"}"#).unwrap();
        assert!(missing.update_check_on_startup);

        let malformed_value = Config::from_json(
            r#"{"theme":"light","update_check_on_startup":"yes","language":"de"}"#,
        )
        .unwrap();
        assert_eq!(malformed_value.language, Language::German);
        assert!(malformed_value.update_check_on_startup);

        let numeric_value =
            Config::from_json(r#"{"theme":"light","update_check_on_startup":0}"#).unwrap();
        assert!(numeric_value.update_check_on_startup);

        let explicit_true = Config::from_json(r#"{"update_check_on_startup":true}"#).unwrap();
        assert!(explicit_true.update_check_on_startup);

        let explicit_false = Config::from_json(r#"{"update_check_on_startup":false}"#).unwrap();
        assert!(!explicit_false.update_check_on_startup);
    }

    #[test]
    fn clamp_helpers_handle_bounds_and_non_finite() {
        assert_eq!(clamp_sidebar_width(240.0), 240.0);
        assert_eq!(clamp_sidebar_width(-1.0), MIN_SIDEBAR_WIDTH);
        assert_eq!(clamp_sidebar_width(5000.0), MAX_SIDEBAR_WIDTH);
        assert_eq!(clamp_sidebar_width(f32::NAN), DEFAULT_SIDEBAR_WIDTH);
        assert_eq!(clamp_sidebar_width(f32::INFINITY), DEFAULT_SIDEBAR_WIDTH);

        assert_eq!(clamp_preview_ratio(0.5), 0.5);
        assert_eq!(clamp_preview_ratio(-1.0), MIN_PREVIEW_RATIO);
        assert_eq!(clamp_preview_ratio(5.0), MAX_PREVIEW_RATIO);
        assert_eq!(clamp_preview_ratio(f32::NAN), DEFAULT_PREVIEW_RATIO);
    }
}
