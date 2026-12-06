//! Keyword highlighting: words such as "error", "warning" or "ok" in output the
//! program did not colour itself are drawn in a colour that says what they mean.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Error,
    Warning,
    Success,
    Info,
}

impl Kind {
    /// The ANSI colour index to draw this kind in. Bright colours stand out on a dark
    /// background; on a light one the normal colours read better.
    pub fn ansi_index(self, background: [u8; 3]) -> usize {
        let base = match self {
            Kind::Error => 1,
            Kind::Warning => 3,
            Kind::Success => 2,
            Kind::Info => 6,
        };
        let [r, g, b] = background.map(u32::from);
        let dark = r * 299 + g * 587 + b * 114 < 128_000;
        if dark { base + 8 } else { base }
    }
}

/// Highlighted words and phrases, matched whole and ignoring case. The words of a
/// phrase must be separated by single spaces.
const KEYWORDS: &[(&str, Kind)] = &[
    ("error", Kind::Error),
    ("errors", Kind::Error),
    ("fail", Kind::Error),
    ("fails", Kind::Error),
    ("failed", Kind::Error),
    ("failure", Kind::Error),
    ("failures", Kind::Error),
    ("fatal", Kind::Error),
    ("critical", Kind::Error),
    ("panic", Kind::Error),
    ("panicked", Kind::Error),
    ("exception", Kind::Error),
    ("denied", Kind::Error),
    ("refused", Kind::Error),
    ("unreachable", Kind::Error),
    ("invalid", Kind::Error),
    ("aborted", Kind::Error),
    ("killed", Kind::Error),
    ("segfault", Kind::Error),
    ("corrupt", Kind::Error),
    ("corrupted", Kind::Error),
    ("not found", Kind::Error),
    ("timed out", Kind::Error),
    ("segmentation fault", Kind::Error),
    ("no such file or directory", Kind::Error),
    ("warning", Kind::Warning),
    ("warnings", Kind::Warning),
    ("warn", Kind::Warning),
    ("deprecated", Kind::Warning),
    ("caution", Kind::Warning),
    ("retrying", Kind::Warning),
    ("ok", Kind::Success),
    ("success", Kind::Success),
    ("successful", Kind::Success),
    ("successfully", Kind::Success),
    ("succeeded", Kind::Success),
    ("passed", Kind::Success),
    ("done", Kind::Success),
    ("completed", Kind::Success),
    ("info", Kind::Info),
    ("notice", Kind::Info),
];

/// A highlighted stretch of a row: columns `start..end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
    pub kind: Kind,
}

/// Letters, digits and `_` make up a word, so `on_error` or `error2` are not "error".
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The keywords in one row of text, given as one `char` per column.
pub fn find(row: &[char]) -> Vec<Span> {
    let mut words = Vec::new();
    let mut i = 0;
    while i < row.len() {
        if is_word(row[i]) {
            let start = i;
            while i < row.len() && is_word(row[i]) {
                i += 1;
            }
            words.push((start, i));
        } else {
            i += 1;
        }
    }
    let mut spans = Vec::new();
    let mut w = 0;
    while w < words.len() {
        match longest_match(row, &words, w) {
            Some((n, kind)) => {
                spans.push(Span { start: words[w].0, end: words[w + n - 1].1, kind });
                w += n;
            }
            None => w += 1,
        }
    }
    spans
}

/// The longest keyword starting at word `w`: how many words it covers, and its kind.
fn longest_match(row: &[char], words: &[(usize, usize)], w: usize) -> Option<(usize, Kind)> {
    let mut best: Option<(usize, Kind)> = None;
    for &(keyword, kind) in KEYWORDS {
        let mut n = 0;
        let matched = keyword.split(' ').all(|part| {
            let Some(&(start, end)) = words.get(w + n) else { return false };
            if n > 0 && !(start == words[w + n - 1].1 + 1 && row[start - 1] == ' ') {
                return false;
            }
            n += 1;
            end - start == part.len() && row[start..end].iter().zip(part.chars()).all(|(a, b)| a.to_ascii_lowercase() == b)
        });
        if matched && best.is_none_or(|(m, _)| n > m) {
            best = Some((n, kind));
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans(text: &str) -> Vec<(String, Kind)> {
        let row: Vec<char> = text.chars().collect();
        find(&row).into_iter().map(|s| (row[s.start..s.end].iter().collect(), s.kind)).collect()
    }

    #[test]
    fn finds_whole_words_ignoring_case() {
        assert_eq!(
            spans("ERROR: build Failed, 3 warnings; tests OK"),
            [
                ("ERROR".into(), Kind::Error),
                ("Failed".into(), Kind::Error),
                ("warnings".into(), Kind::Warning),
                ("OK".into(), Kind::Success),
            ]
        );
        assert_eq!(spans("on_error errorless error2 terror okay"), []);
        assert_eq!(spans("[INFO] done"), [("INFO".into(), Kind::Info), ("done".into(), Kind::Success)]);
    }

    #[test]
    fn phrases_need_single_spaces() {
        assert_eq!(
            spans("ls: cannot access 'x': No such file or directory"),
            [("No such file or directory".into(), Kind::Error)]
        );
        assert_eq!(spans("bash: foo: command not found"), [("not found".into(), Kind::Error)]);
        assert_eq!(spans("not  found"), []);
        assert_eq!(spans("not\0found"), []);
    }

    #[test]
    fn bright_colours_on_dark_backgrounds_only() {
        assert_eq!(Kind::Error.ansi_index([0x1C, 0x1C, 0x23]), 9);
        assert_eq!(Kind::Error.ansi_index([0xFA, 0xFA, 0xFA]), 1);
        assert_eq!(Kind::Success.ansi_index([0, 0, 0]), 10);
        assert_eq!(Kind::Warning.ansi_index([255, 255, 255]), 3);
    }
}
