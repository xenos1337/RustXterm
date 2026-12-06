//! Text helpers for selecting and copying: word boundaries, URLs, trimming.

/// Characters that end a word for double-click selection: the user's
/// separators plus whitespace (empty cells are spaces).
pub fn semantic_chars(separators: &str) -> String {
    let mut chars = separators.to_owned();
    for c in [' ', '\t'] {
        if !chars.contains(c) {
            chars.push(c);
        }
    }
    chars
}

/// Strip trailing spaces and tabs from every line of copied text.
pub fn trim_trailing_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(line.trim_end_matches([' ', '\t']));
    }
    out
}

/// Whether `c` can be part of a plain-text URL (`\0` marks the spacer cell of a wide character).
pub fn is_url_char(c: char) -> bool {
    !c.is_whitespace() && c != '\0' && !"<>\"'`{}|\\^".contains(c)
}

/// Columns (inclusive) of a plain-text `http://`, `https://` or `ftp://` URL
/// in the run of URL characters around `col` of a line (one char per column),
/// without trailing punctuation. The URL may start after `col` (`x=https://…`).
pub fn url_span(text: &[char], col: usize) -> Option<(usize, usize)> {
    if !text.get(col).is_some_and(|c| is_url_char(*c)) {
        return None;
    }
    let mut start = col;
    while start > 0 && is_url_char(text[start - 1]) {
        start -= 1;
    }
    let mut end = col;
    while end + 1 < text.len() && is_url_char(text[end + 1]) {
        end += 1;
    }
    while end > start && ".,;:!?)]".contains(text[end]) {
        end -= 1;
    }
    let token: String = text[start..=end].iter().collect();
    let at = ["https://", "http://", "ftp://"].iter().filter_map(|s| token.find(s)).min()?;
    Some((start + token[..at].chars().count(), end))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn trims_trailing_whitespace_per_line() {
        assert_eq!(trim_trailing_whitespace("a  \nb\t\n  c  "), "a\nb\n  c");
        assert_eq!(trim_trailing_whitespace("line \n"), "line\n", "keeps the final newline");
        assert_eq!(trim_trailing_whitespace("   "), "");
    }

    #[test]
    fn whitespace_always_separates_words() {
        let s = semantic_chars("/");
        assert!(s.contains('/') && s.contains(' ') && s.contains('\t'));
        assert_eq!(semantic_chars(" \t,"), " \t,");
    }

    #[test]
    fn finds_urls_without_trailing_punctuation() {
        let line = chars("see (https://example.com/a?b=1), ok");
        let (s, e) = url_span(&line, 12).unwrap();
        assert_eq!(line[s..=e].iter().collect::<String>(), "https://example.com/a?b=1");
        assert_eq!(url_span(&line, 0), None, "plain word");
        assert_eq!(url_span(&line, 3), None, "space");
        let line = chars("url=http://x.y/z.");
        let (s, e) = url_span(&line, 0).unwrap();
        assert_eq!((s, e), (4, 15));
    }
}
