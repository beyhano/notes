//! Persistent application configuration stored as a tiny JSON document.
//!
//! The format is intentionally limited to:
//! `{"theme":"dark","last_folder":"/path/to/notes"}`
//! so the app can avoid pulling in a serialization dependency.

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::theme::ThemeKind;

/// User preferences persisted between sessions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub theme: ThemeKind,
    pub last_folder: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            theme: ThemeKind::Dark,
            last_folder: None,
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
                "could not determine the config directory",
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
        if let Some(folder) = &self.last_folder {
            output.push_str(",\"last_folder\":\"");
            let folder = folder.to_string_lossy();
            output.push_str(&escape_json_string(folder.as_ref()));
            output.push('"');
        }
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
    fn json_round_trips_theme_and_folder() {
        let config = Config {
            theme: ThemeKind::Light,
            last_folder: Some(PathBuf::from("/tmp/my notes")),
        };
        let json = config.to_json();
        assert_eq!(
            json.trim(),
            r#"{"theme":"light","last_folder":"/tmp/my notes"}"#
        );
        assert_eq!(Config::from_json(&json), Some(config));
    }

    #[test]
    fn json_round_trips_without_folder() {
        let config = Config {
            theme: ThemeKind::Dark,
            last_folder: None,
        };
        let json = config.to_json();
        assert_eq!(json.trim(), r#"{"theme":"dark"}"#);
        assert_eq!(Config::from_json(&json), Some(config));
    }

    #[test]
    fn json_round_trips_escaped_characters() {
        let folder = "/tmp/a\"b\\c\n\t\u{1f600}";
        let config = Config {
            theme: ThemeKind::Dark,
            last_folder: Some(PathBuf::from(folder)),
        };
        let json = config.to_json();
        assert_eq!(Config::from_json(&json), Some(config));
        assert_eq!(
            Config::from_json(r#"{"theme":"light","last_folder":null}"#),
            Some(Config {
                theme: ThemeKind::Light,
                last_folder: None,
            })
        );
        assert_eq!(
            Config::from_json(r#"{"last_folder":"/x","theme":"dark","future":[1,{"a":true}]}"#),
            Some(Config {
                theme: ThemeKind::Dark,
                last_folder: Some(PathBuf::from("/x")),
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
            last_folder: Some(PathBuf::from("/home/user/notes")),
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
    fn defaults_use_dark_theme() {
        let config = Config::default();
        assert_eq!(config.theme, ThemeKind::Dark);
        assert_eq!(config.last_folder, None);
    }
}
