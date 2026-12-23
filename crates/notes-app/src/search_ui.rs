//! Search panel state helpers: debounce constant, query highlighting, and status text.

use std::ops::Range;

use crate::i18n::{Language, TextKey, tr, tr_args};

pub const SEARCH_DEBOUNCE_MS: u64 = 200;

/// Returns case-insensitive match ranges of `query` inside `text` as UTF-8 byte
/// ranges suitable for styling.
pub fn highlight_ranges(text: &str, query: &str) -> Vec<Range<usize>> {
    let query = query.trim();
    if query.is_empty() || text.is_empty() {
        return Vec::new();
    }
    let mut query_chars = Vec::new();
    for ch in query.chars() {
        query_chars.extend(ch.to_lowercase());
    }
    if query_chars.is_empty() {
        return Vec::new();
    }

    let mut lowered: Vec<(usize, char)> = Vec::new();
    for (byte_idx, ch) in text.char_indices() {
        for lower in ch.to_lowercase() {
            lowered.push((byte_idx, lower));
        }
    }

    let mut ranges: Vec<Range<usize>> = Vec::new();
    let mut index = 0;
    while index + query_chars.len() <= lowered.len() {
        let matches = lowered[index..index + query_chars.len()]
            .iter()
            .map(|(_, ch)| *ch)
            .eq(query_chars.iter().copied());
        if matches {
            let start_byte = lowered[index].0;
            let last_byte = lowered[index + query_chars.len() - 1].0;
            let end_byte = text[last_byte..]
                .chars()
                .next()
                .map_or(text.len(), |ch| last_byte + ch.len_utf8());
            if let Some(last) = ranges.last_mut()
                && last.end >= start_byte
            {
                last.end = last.end.max(end_byte);
            } else {
                ranges.push(start_byte..end_byte);
            }
            index += query_chars.len();
        } else {
            index += 1;
        }
    }
    ranges
}

/// Human-readable state label for the search panel/status bar.
pub fn search_summary(
    language: Language,
    query: &str,
    searching: bool,
    result_count: usize,
) -> String {
    if query.trim().is_empty() {
        tr(language, TextKey::SearchTypeToSearch).to_string()
    } else if searching {
        tr(language, TextKey::Searching).to_string()
    } else if result_count == 0 {
        tr(language, TextKey::NoResults).to_string()
    } else if result_count == 1 {
        tr(language, TextKey::OneResult).to_string()
    } else {
        tr_args(language, TextKey::NResults, &[&result_count.to_string()])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_are_case_insensitive_and_multiple() {
        assert_eq!(highlight_ranges("Needle here", "needle"), vec![0..6]);
        assert_eq!(
            highlight_ranges("one NEEDLE two needle", "needle"),
            vec![4..10, 15..21]
        );
        assert!(highlight_ranges("nothing", "needle").is_empty());
        assert!(highlight_ranges("anything", "   ").is_empty());
    }

    #[test]
    fn highlights_handle_multibyte_text_without_splitting_chars() {
        let text = "héllo wörld héllo";
        let ranges = highlight_ranges(text, "HÉ");
        assert_eq!(ranges.len(), 2);
        for range in &ranges {
            assert!(text.is_char_boundary(range.start));
            assert!(text.is_char_boundary(range.end));
        }
        assert_eq!(&text[ranges[0].clone()], "hé");
        assert_eq!(&text[ranges[1].clone()], "hé");
    }

    #[test]
    fn summary_covers_empty_searching_results_states() {
        assert_eq!(
            search_summary(Language::English, "", false, 0),
            "Type to search"
        );
        assert_eq!(
            search_summary(Language::English, "   ", false, 0),
            "Type to search"
        );
        assert_eq!(
            search_summary(Language::English, "abc", true, 0),
            "Searching…"
        );
        assert_eq!(
            search_summary(Language::English, "abc", false, 0),
            "No results"
        );
        assert_eq!(
            search_summary(Language::English, "abc", false, 1),
            "1 result"
        );
        assert_eq!(
            search_summary(Language::English, "abc", false, 3),
            "3 results"
        );
        assert_eq!(
            search_summary(Language::Turkish, "abc", false, 3),
            "3 sonuç"
        );
        assert_eq!(
            search_summary(Language::German, "", false, 0),
            "Zum Suchen tippen"
        );
    }
}
