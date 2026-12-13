//! Output highlighting in the style of MobaXterm. In output the program did not colour
//! itself, text that means something is drawn in a colour that says what it is: words
//! such as "error", "warning" or "ok", HTTP methods and status codes, IP and MAC
//! addresses, and web links. Each group can be turned off on its own ([`HighlightRules`]).

use super::select;
use crate::config::HighlightRules;

/// What a highlighted stretch of text is; decides its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Failures: "error", "denied", HTTP 5xx (red).
    Error,
    /// Trouble short of failure: "warning", "deprecated", HTTP 4xx (yellow).
    Warning,
    /// "ok", "done", HTTP 2xx (green).
    Success,
    /// Neutral notes: "info", HTTP methods, HTTP 1xx and 3xx (cyan).
    Info,
    /// IPv4, IPv6 and MAC addresses (magenta).
    Address,
    /// Web links (blue).
    Link,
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
            Kind::Address => 5,
            Kind::Link => 4,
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

/// The highlighted stretches of one row of text, given as one `char` per column (`\0`
/// for the spacer cell after a wide character), sorted by column. Where groups overlap,
/// links win over addresses, addresses over HTTP and HTTP over keywords, so an address
/// or a word inside a link is not coloured on its own.
pub fn find(row: &[char], rules: HighlightRules) -> Vec<Span> {
    let mut spans = Vec::new();
    if rules.links {
        links(row, &mut spans);
    }
    if rules.addresses {
        ipv4_addresses(row, &mut spans);
        ipv6_and_mac_addresses(row, &mut spans);
    }
    if rules.http || rules.keywords {
        let words = words(row);
        if rules.http {
            http(row, &words, &mut spans);
        }
        if rules.keywords {
            keywords(row, &words, &mut spans);
        }
    }
    spans.sort_by_key(|s| s.start);
    spans
}

/// Add `span` unless it overlaps one found by a group that comes first.
fn push(spans: &mut Vec<Span>, span: Span) {
    if !spans.iter().any(|s| s.start < span.end && span.start < s.end) {
        spans.push(span);
    }
}

/// Letters, digits and `_` make up a word, so `on_error` or `error2` are not "error".
fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Column ranges (`start..end`) of the words of `row`.
fn words(row: &[char]) -> Vec<(usize, usize)> {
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
    words
}

/// Web links: the first `http://`, `https://` or `ftp://` URL of each run of URL characters.
fn links(row: &[char], spans: &mut Vec<Span>) {
    let mut i = 0;
    while i < row.len() {
        if !select::is_url_char(row[i]) {
            i += 1;
            continue;
        }
        let run = i;
        while i < row.len() && select::is_url_char(row[i]) {
            i += 1;
        }
        if row[run..i].windows(3).any(|w| w == [':', '/', '/'])
            && let Some((start, end)) = select::url_span(row, run)
        {
            push(spans, Span { start, end: end + 1, kind: Kind::Link });
        }
    }
}

/// End of the run of at most `max` ASCII digits that starts at `start`.
fn digits_end(row: &[char], start: usize, max: usize) -> usize {
    let mut end = start;
    while end < row.len() && end - start < max && row[end].is_ascii_digit() {
        end += 1;
    }
    end
}

/// The decimal number in `row[start..end]` (ASCII digits only).
fn number(row: &[char], start: usize, end: usize) -> u32 {
    row[start..end].iter().fold(0, |n, c| n * 10 + c.to_digit(10).unwrap_or(0))
}

/// `:port` or `/prefix` (`prefix_max`: 32 for IPv4, 128 for IPv6) right after an address
/// that ends at `end`; returns the new end.
fn port_or_prefix(row: &[char], end: usize, port: bool, prefix_max: u32) -> usize {
    let (digits, limit) = match row.get(end) {
        Some(':') if port => (5, 65_535),
        Some('/') => (3, prefix_max),
        _ => return end,
    };
    let stop = digits_end(row, end + 1, digits);
    let fits = stop > end + 1 && number(row, end + 1, stop) <= limit;
    if fits && !row.get(stop).is_some_and(|c| is_word(*c)) { stop } else { end }
}

/// IPv4 addresses, with an optional `:port` or `/prefix`. Dotted numbers that are part
/// of something else are left alone: versions such as `Chrome/120.0.0.0` (after a `/`),
/// `v1.2.3.4`, and longer ones such as `1.2.3.4.5`.
fn ipv4_addresses(row: &[char], spans: &mut Vec<Span>) {
    let mut i = 0;
    while i < row.len() {
        let starts = row[i].is_ascii_digit()
            && (i == 0 || !(is_word(row[i - 1]) || row[i - 1] == '.' || row[i - 1] == '/'));
        match starts.then(|| ipv4_end(row, i)).flatten() {
            Some(end) => {
                push(spans, Span { start: i, end, kind: Kind::Address });
                i = end;
            }
            None => i += 1,
        }
    }
}

/// End of the IPv4 address (with its port or prefix) that starts at `start`, if any.
fn ipv4_end(row: &[char], start: usize) -> Option<usize> {
    let mut i = start;
    for part in 0..4 {
        if part > 0 {
            if row.get(i) != Some(&'.') {
                return None;
            }
            i += 1;
        }
        let end = digits_end(row, i, 3);
        if end == i || number(row, i, end) > 255 {
            return None;
        }
        i = end;
    }
    let next = row.get(i).copied();
    let longer = next == Some('.') && row.get(i + 1).is_some_and(|c| c.is_ascii_digit());
    if next.is_some_and(is_word) || longer {
        return None;
    }
    Some(port_or_prefix(row, i, true, 32))
}

/// IPv6 addresses (with an optional `/prefix`) and colon-separated MAC addresses. Times
/// such as `10:42:07` are neither: IPv6 needs `::` or all eight groups, MAC six pairs.
fn ipv6_and_mac_addresses(row: &[char], spans: &mut Vec<Span>) {
    let is_part = |c: char| c.is_ascii_hexdigit() || c == ':';
    let mut i = 0;
    while i < row.len() {
        if !is_part(row[i]) {
            i += 1;
            continue;
        }
        let mut start = i;
        while i < row.len() && is_part(row[i]) {
            i += 1;
        }
        let mut end = i;
        // A lone colon at either end is punctuation: "addr: fe80::1", "fe80::1: down".
        if row[start] == ':' && row.get(start + 1) != Some(&':') {
            start += 1;
        }
        if end > start + 1 && row[end - 1] == ':' && row[end - 2] != ':' {
            end -= 1;
        }
        if end <= start || row[start..end].iter().filter(|c| **c == ':').count() < 2 {
            continue;
        }
        // Not part of a word or a path: `Vec::new`, `std::fs`, `/a:b::c`.
        let before = start.checked_sub(1).map(|k| row[k]);
        let after = row.get(end).copied();
        let dotted = after == Some('.') && row.get(end + 1).is_some_and(|c| c.is_ascii_alphanumeric());
        if before.is_some_and(|c| is_word(c) || c == '.' || c == '/') || after.is_some_and(is_word) || dotted {
            continue;
        }
        let text: String = row[start..end].iter().collect();
        let end = if is_mac(&text) {
            end
        } else if is_ipv6(&text) {
            port_or_prefix(row, end, false, 128)
        } else {
            continue;
        };
        push(spans, Span { start, end, kind: Kind::Address });
    }
}

/// `aa:bb:cc:dd:ee:ff` (the caller made sure there are only hex digits and colons).
fn is_mac(text: &str) -> bool {
    let groups: Vec<&str> = text.split(':').collect();
    groups.len() == 6 && groups.iter().all(|g| g.len() == 2)
}

/// An IPv6 address of hex digits and colons: eight groups of up to four digits, or
/// fewer with one `::` standing for the missing zero groups.
fn is_ipv6(text: &str) -> bool {
    if text.contains(":::") {
        return false;
    }
    let compressed = text.matches("::").count();
    let groups: Vec<&str> = text.split(':').filter(|g| !g.is_empty()).collect();
    if groups.is_empty() || groups.iter().any(|g| g.len() > 4) {
        return false;
    }
    match compressed {
        0 => groups.len() == 8 && text.split(':').count() == 8,
        1 => groups.len() <= 7,
        _ => false,
    }
}

/// HTTP request methods; matched in capitals only, the way requests and logs write them.
const METHODS: [&str; 9] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "CONNECT", "TRACE"];

fn is_method(token: &[char]) -> bool {
    let token = token.strip_prefix(&['"']).unwrap_or(token);
    METHODS.iter().any(|m| m.chars().eq(token.iter().copied()))
}

/// `HTTP/1.1`, `HTTP/2`, or `HTTP/1.0"` at the end of a quoted request line.
fn is_protocol(token: &[char]) -> bool {
    let token = token.strip_suffix(&['"']).unwrap_or(token);
    match token.strip_prefix(&['H', 'T', 'T', 'P', '/']) {
        Some([major]) => major.is_ascii_digit(),
        Some([major, '.', minor]) => major.is_ascii_digit() && minor.is_ascii_digit(),
        _ => false,
    }
}

/// Whether `row` continues at `at` with `prefix`, ignoring ASCII case.
fn continues_with(row: &[char], at: usize, prefix: &str) -> bool {
    let mut k = at;
    prefix.chars().all(|p| {
        let same = row.get(k).is_some_and(|c| c.eq_ignore_ascii_case(&p));
        k += 1;
        same
    })
}

/// The space-separated token that ends before column `at` (spaces in between skipped).
fn token_before(row: &[char], at: usize) -> Option<(usize, usize)> {
    let mut end = at;
    while end > 0 && row[end - 1] == ' ' {
        end -= 1;
    }
    let mut start = end;
    while start > 0 && row[start - 1] != ' ' {
        start -= 1;
    }
    (start < end).then_some((start, end))
}

/// The kind of a three-digit HTTP status code: 2xx success, 4xx warning, 5xx error,
/// 1xx and 3xx neutral.
fn status_kind(word: &[char]) -> Option<Kind> {
    let [class, b, c] = word else { return None };
    if !(b.is_ascii_digit() && c.is_ascii_digit()) {
        return None;
    }
    match class {
        '1' | '3' => Some(Kind::Info),
        '2' => Some(Kind::Success),
        '4' => Some(Kind::Warning),
        '5' => Some(Kind::Error),
        _ => None,
    }
}

/// Whether the number at `start` stands where logs and responses put a status code:
/// after `status=` / `"status":`, after the protocol (`"GET / HTTP/1.1" 404`,
/// `HTTP/2 200`), or after a method and path (`GET /api 500`).
fn is_status_position(row: &[char], start: usize) -> bool {
    let mut k = start;
    while k > 0 && row[k - 1] == ' ' {
        k -= 1;
    }
    let before: String = row[k.saturating_sub(14)..k].iter().collect::<String>().to_ascii_lowercase();
    let labels = ["status=", "status:", "status\":", "status_code=", "status_code:", "status_code\":"];
    if labels.iter().any(|label| before.ends_with(label)) {
        return true;
    }
    if k == start {
        return false;
    }
    let Some((s, e)) = token_before(row, start) else { return false };
    let token = &row[s..e];
    is_protocol(token) || (token[0] == '/' && token_before(row, s).is_some_and(|(s, e)| is_method(&row[s..e])))
}

/// HTTP methods followed by a path or URL (`GET /index.html`) and status codes in the
/// places [`is_status_position`] accepts.
fn http(row: &[char], words: &[(usize, usize)], spans: &mut Vec<Span>) {
    for &(start, end) in words {
        let word = &row[start..end];
        let target = row.get(end) == Some(&' ')
            && (matches!(row.get(end + 1), Some('/' | '*')) || continues_with(row, end + 1, "http"));
        if target && is_method(word) {
            push(spans, Span { start, end, kind: Kind::Info });
            continue;
        }
        let decimal = row.get(end) == Some(&'.') && row.get(end + 1).is_some_and(|c| c.is_ascii_digit());
        if let Some(kind) = status_kind(word)
            && !decimal
            && is_status_position(row, start)
        {
            push(spans, Span { start, end, kind });
        }
    }
}

/// Keywords and phrases from [`KEYWORDS`], longest match first.
fn keywords(row: &[char], words: &[(usize, usize)], spans: &mut Vec<Span>) {
    let mut w = 0;
    while w < words.len() {
        match longest_match(row, words, w) {
            Some((n, kind)) => {
                push(spans, Span { start: words[w].0, end: words[w + n - 1].1, kind });
                w += n;
            }
            None => w += 1,
        }
    }
}

/// The longest keyword starting at word `w`: how many words it covers, and its kind.
fn longest_match(row: &[char], words: &[(usize, usize)], w: usize) -> Option<(usize, Kind)> {
    // Most words in terminal output cannot start a keyword. Avoid splitting
    // every phrase and scanning its words for each such token.
    let first = row[words[w].0].to_ascii_lowercase();
    if !first.is_ascii_lowercase() {
        return None;
    }
    let mut best: Option<(usize, Kind)> = None;
    for &(keyword, kind) in KEYWORDS {
        if keyword.as_bytes()[0] != first as u8 {
            continue;
        }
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

    fn spans_with(text: &str, rules: HighlightRules) -> Vec<(String, Kind)> {
        let row: Vec<char> = text.chars().collect();
        find(&row, rules).into_iter().map(|s| (row[s.start..s.end].iter().collect(), s.kind)).collect()
    }

    fn spans(text: &str) -> Vec<(String, Kind)> {
        spans_with(text, HighlightRules::default())
    }

    fn texts(text: &str) -> Vec<String> {
        spans(text).into_iter().map(|(t, _)| t).collect()
    }

    #[test]
    fn web_server_log_line() {
        // Made-up data: a documentation address (RFC 5737) and example.com (RFC 2606).
        let line = r#"203.0.113.42 - - [10/Oct/2026:13:55:36 +0000] "GET /images/logo.png HTTP/1.1" 404 512 "https://example.com/blog/post.html" "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36""#;
        assert_eq!(
            spans(line),
            [
                ("203.0.113.42".into(), Kind::Address),
                ("GET".into(), Kind::Info),
                ("404".into(), Kind::Warning),
                ("https://example.com/blog/post.html".into(), Kind::Link),
            ]
        );
    }

    #[test]
    fn http_status_codes_by_class_where_logs_put_them() {
        assert_eq!(spans("< HTTP/1.1 200 OK"), [("200".into(), Kind::Success), ("OK".into(), Kind::Success)]);
        assert_eq!(spans("HTTP/2 503"), [("503".into(), Kind::Error)]);
        assert_eq!(spans("POST /login 302 4ms"), [("POST".into(), Kind::Info), ("302".into(), Kind::Info)]);
        assert_eq!(spans(r#"{"status":500,"path":"/x"}"#), [("500".into(), Kind::Error)]);
        assert_eq!(spans("level=warn status=404"), [("warn".into(), Kind::Warning), ("404".into(), Kind::Warning)]);
        assert_eq!(spans("> GET https://example.com/ HTTP/1.1")[0], ("GET".into(), Kind::Info));
        // Numbers and capitals that only look like it.
        assert_eq!(texts("took 404 ms on port 443, 200 files"), Vec::<String>::new());
        assert_eq!(texts("HTTP/1.1 200.5 GET it, PUT them DELETE"), Vec::<String>::new());
    }

    #[test]
    fn addresses_and_what_only_looks_like_one() {
        assert_eq!(texts("inet 192.168.1.10/24 brd 192.168.1.255"), ["192.168.1.10/24", "192.168.1.255"]);
        assert_eq!(texts("ssh to 10.0.0.5:2222 (from 127.0.0.1)."), ["10.0.0.5:2222", "127.0.0.1"]);
        assert_eq!(texts("inet6 fe80::1c2d:3eff:fe4a:5b6c/64 scope link"), ["fe80::1c2d:3eff:fe4a:5b6c/64"]);
        assert_eq!(texts("[::1]:8080 addr:2001:db8:85a3:0:0:8a2e:370:7334"), ["::1", "2001:db8:85a3:0:0:8a2e:370:7334"]);
        assert_eq!(texts("link/ether 00:1a:2b:3c:4d:5e brd ff:ff:ff:ff:ff:ff"), ["00:1a:2b:3c:4d:5e", "ff:ff:ff:ff:ff:ff"]);
        assert_eq!(spans("10.0.0.1")[0].1, Kind::Address);
        let lookalikes = "at 10:42:07 Chrome/120.0.0.0 v1.2.3.4 1.2.3.4.5 999.1.1.1 Vec::new std::fs 12:34 dead:beef";
        assert_eq!(texts(lookalikes), Vec::<String>::new());
    }

    #[test]
    fn links_win_over_what_is_inside_them() {
        assert_eq!(spans("see https://10.0.0.1/error."), [("https://10.0.0.1/error".into(), Kind::Link)]);
        assert_eq!(texts("url=http://x.y/z, ftp://h/f"), ["http://x.y/z", "ftp://h/f"]);
    }

    #[test]
    fn each_group_can_be_turned_off() {
        let line = "GET /x HTTP/1.1 500 from 10.0.0.1 failed, see http://h/";
        let none = HighlightRules { keywords: false, http: false, addresses: false, links: false };
        assert_eq!(spans_with(line, none), []);
        let only = |rules: HighlightRules| -> Vec<String> { spans_with(line, rules).into_iter().map(|(t, _)| t).collect() };
        assert_eq!(only(HighlightRules { keywords: true, ..none }), ["failed"]);
        assert_eq!(only(HighlightRules { http: true, ..none }), ["GET", "500"]);
        assert_eq!(only(HighlightRules { addresses: true, ..none }), ["10.0.0.1"]);
        assert_eq!(only(HighlightRules { links: true, ..none }), ["http://h/"]);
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
        assert_eq!(Kind::Address.ansi_index([0, 0, 0]), 13);
        assert_eq!(Kind::Link.ansi_index([255, 255, 255]), 4);
    }
}
