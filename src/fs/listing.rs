//! Parsers for directory listings in text form: FTP `MLSD` facts, Unix `ls -l`
//! lines (FTP `LIST`, SFTP long names) and DOS/IIS `LIST` lines.

use chrono::{Datelike, NaiveDate, NaiveDateTime, TimeZone, Utc};

use super::Entry;

/// A parsed listing line. `link_target` is set for `name -> target` symlinks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Parsed {
    pub entry: Entry,
    pub link_target: Option<String>,
}

/// One `MLSD` line: `fact=value;fact=value; name`. `cdir`/`pdir` entries are skipped.
pub fn parse_mlsd(line: &str) -> Option<Parsed> {
    let line = line.trim_end_matches(['\r', '\n']);
    let (facts, name) = line.split_once(' ')?;
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    let mut entry = Entry {
        name: name.to_owned(),
        ..Default::default()
    };
    let mut link_target = None;
    let mut owner_id = String::new();
    let mut group_id = String::new();
    for fact in facts.split(';').filter(|f| !f.is_empty()) {
        let (key, value) = fact.split_once('=').unwrap_or((fact, ""));
        match key.to_ascii_lowercase().as_str() {
            "type" => {
                let v = value.to_ascii_lowercase();
                match v.as_str() {
                    "cdir" | "pdir" => return None,
                    "dir" => entry.is_dir = true,
                    "file" => {}
                    _ if v.starts_with("os.unix=slink") || v.starts_with("os.unix=symlink") => {
                        entry.is_link = true;
                        if let Some((_, target)) = value.split_once(':') && !target.is_empty() {
                            link_target = Some(target.to_owned());
                        }
                    }
                    _ => {}
                }
            }
            "size" | "sizd" => entry.size = value.parse().unwrap_or(0),
            "modify" => entry.mtime = parse_mlsd_time(value),
            "unix.mode" => entry.perms = mode_to_perms(value).unwrap_or_default(),
            "unix.ownername" => entry.owner = value.to_owned(),
            "unix.groupname" => entry.group = value.to_owned(),
            "unix.owner" | "unix.uid" => owner_id = value.to_owned(),
            "unix.group" | "unix.gid" => group_id = value.to_owned(),
            _ => {}
        }
    }
    if entry.owner.is_empty() {
        entry.owner = owner_id;
    }
    if entry.group.is_empty() {
        entry.group = group_id;
    }
    if entry.is_dir {
        entry.size = 0;
    }
    Some(Parsed { entry, link_target })
}

/// `YYYYMMDDHHMMSS[.sss]` (UTC).
fn parse_mlsd_time(value: &str) -> Option<i64> {
    let digits = value.split('.').next()?;
    let dt = NaiveDateTime::parse_from_str(digits, "%Y%m%d%H%M%S").ok()?;
    Some(dt.and_utc().timestamp())
}

/// Octal mode (`0755`, `40755`) to `rwxr-xr-x`.
fn mode_to_perms(value: &str) -> Option<String> {
    let mode = u32::from_str_radix(value, 8).ok()?;
    let mut out = String::with_capacity(9);
    for shift in [6, 3, 0] {
        let bits = (mode >> shift) & 7;
        out.push(if bits & 4 != 0 { 'r' } else { '-' });
        out.push(if bits & 2 != 0 { 'w' } else { '-' });
        out.push(if bits & 1 != 0 { 'x' } else { '-' });
    }
    Some(out)
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

fn month(token: &str) -> Option<u32> {
    let t = token.to_ascii_lowercase();
    MONTHS.iter().position(|m| t == *m).map(|i| i as u32 + 1)
}

/// Whitespace-separated tokens with their byte offsets.
fn tokens(line: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, c) in line.char_indices() {
        if c.is_whitespace() {
            if let Some(s) = start.take() {
                out.push((s, &line[s..i]));
            }
        } else if start.is_none() {
            start = Some(i);
        }
    }
    if let Some(s) = start {
        out.push((s, &line[s..]));
    }
    out
}

/// The text after token `idx` and the single space that follows it (names may
/// contain or even start with further spaces).
fn rest_after<'a>(line: &'a str, toks: &[(usize, &str)], idx: usize) -> &'a str {
    let (pos, tok) = toks[idx];
    let rest = &line[pos + tok.len()..];
    rest.strip_prefix(' ').unwrap_or_else(|| rest.trim_start())
}

fn split_link(name: &str, is_link: bool) -> (String, Option<String>) {
    if is_link && let Some((n, target)) = name.split_once(" -> ") {
        return (n.to_owned(), Some(target.to_owned()));
    }
    (name.to_owned(), None)
}

/// Year for an `ls` date without one: the most recent year that is not more than a
/// day in the future (listings show the time instead of the year for recent files).
fn infer_year(mon: u32, day: u32, now: NaiveDateTime) -> i32 {
    let year = now.year();
    match NaiveDate::from_ymd_opt(year, mon, day) {
        Some(d) if d > now.date() + chrono::Duration::days(1) => year - 1,
        _ => year,
    }
}

/// A Unix `ls -l` line, e.g. `drwxr-xr-x  2 root root 4096 Jan  1 12:34 name`.
/// Dates are taken as UTC. `now` decides the year of recent dates.
pub fn parse_unix_with_now(line: &str, now: NaiveDateTime) -> Option<Parsed> {
    let line = line.trim_end_matches(['\r', '\n']);
    let toks = tokens(line);
    let perms_tok = toks.first()?.1;
    let kind = perms_tok.chars().next()?;
    if !"-dlbcps".contains(kind) || perms_tok.len() < 10 {
        return None;
    }
    // Find the date: `Mon DD HH:MM|YYYY` or ISO `YYYY-MM-DD HH:MM`, preceded by the size.
    // A name token must follow the date.
    let mut date_at = None;
    for i in 2..toks.len() {
        let t = toks[i].1;
        if !toks[i - 1].1.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if let Some(m) = month(t) {
            let day = toks.get(i + 1).and_then(|d| d.1.parse::<u32>().ok());
            if let Some(day) = day.filter(|d| (1..=31).contains(d)) && i + 3 < toks.len() {
                date_at = Some((i, i + 2, DateKind::Month(m, day)));
                break;
            }
        } else if t.len() == 10 && NaiveDate::parse_from_str(t, "%Y-%m-%d").is_ok() && i + 2 < toks.len() {
            date_at = Some((i, i + 1, DateKind::Iso));
            break;
        }
    }
    let (date_idx, last_idx, kind_of_date) = date_at?;
    let size: u64 = toks[date_idx - 1].1.parse().ok()?;
    let mtime = match kind_of_date {
        DateKind::Month(mon, day) => {
            let t = toks[last_idx].1;
            if let Some((h, m)) = t.split_once(':') {
                let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
                let year = infer_year(mon, day, now);
                NaiveDate::from_ymd_opt(year, mon, day).and_then(|d| d.and_hms_opt(h, m, 0))
            } else {
                let year: i32 = t.parse().ok()?;
                NaiveDate::from_ymd_opt(year, mon, day).and_then(|d| d.and_hms_opt(0, 0, 0))
            }
        }
        DateKind::Iso => {
            let d = NaiveDate::parse_from_str(toks[date_idx].1, "%Y-%m-%d").ok()?;
            let t = toks[last_idx].1;
            let hm: Vec<&str> = t.split(':').collect();
            let h = hm.first()?.parse().ok()?;
            let m = hm.get(1)?.parse().ok()?;
            d.and_hms_opt(h, m, 0)
        }
    }
    .map(|dt| Utc.from_utc_datetime(&dt).timestamp());
    let raw_name = rest_after(line, &toks, last_idx);
    let is_link = kind == 'l';
    let (name, link_target) = split_link(raw_name, is_link);
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    // perms, [links], owner, [group], size: the owner/group columns are the ones
    // between the link count and the size.
    let between: Vec<&str> = toks[1..date_idx - 1].iter().map(|t| t.1).collect();
    let (owner, group) = match between.as_slice() {
        [_links, owner, group, ..] => (owner.to_string(), group.to_string()),
        [first, second] if first.chars().all(|c| c.is_ascii_digit()) => (second.to_string(), String::new()),
        [owner, group] => (owner.to_string(), group.to_string()),
        [owner] => (owner.to_string(), String::new()),
        _ => (String::new(), String::new()),
    };
    let is_dir = kind == 'd';
    Some(Parsed {
        entry: Entry {
            name,
            is_dir,
            is_link,
            size: if is_dir { 0 } else { size },
            mtime,
            perms: perms_tok[1..10].to_owned(),
            owner,
            group,
            hidden: false,
        },
        link_target,
    })
}

enum DateKind {
    Month(u32, u32),
    Iso,
}

/// A DOS/IIS line: `01-02-23  10:20AM  <DIR>  name` or `01-02-2023  22:05  1234 name`.
pub fn parse_dos(line: &str) -> Option<Parsed> {
    let line = line.trim_end_matches(['\r', '\n']);
    let toks = tokens(line);
    if toks.len() < 4 {
        return None;
    }
    let date = toks[0].1;
    let parts: Vec<&str> = date.split(['-', '/']).collect();
    if parts.len() != 3 {
        return None;
    }
    let (mon, day, year): (u32, u32, i32) = (parts[0].parse().ok()?, parts[1].parse().ok()?, parts[2].parse().ok()?);
    let year = match year {
        0..=69 => 2000 + year,
        70..=99 => 1900 + year,
        y => y,
    };
    let time = toks[1].1.to_ascii_uppercase();
    let (hm, pm) = if let Some(t) = time.strip_suffix("PM") {
        (t, Some(true))
    } else if let Some(t) = time.strip_suffix("AM") {
        (t, Some(false))
    } else {
        (time.as_str(), None)
    };
    let (h, m) = hm.split_once(':')?;
    let (mut h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    match pm {
        Some(true) if h < 12 => h += 12,
        Some(false) if h == 12 => h = 0,
        _ => {}
    }
    let mtime = NaiveDate::from_ymd_opt(year, mon, day)
        .and_then(|d| d.and_hms_opt(h, m, 0))
        .map(|dt| Utc.from_utc_datetime(&dt).timestamp());
    let (is_dir, size) = if toks[2].1.eq_ignore_ascii_case("<DIR>") {
        (true, 0)
    } else {
        (false, toks[2].1.replace(',', "").parse().ok()?)
    };
    let name = rest_after(line, &toks, 2).trim_start().to_owned();
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    Some(Parsed {
        entry: Entry {
            name,
            is_dir,
            size,
            mtime,
            ..Default::default()
        },
        link_target: None,
    })
}

/// A `LIST` line in any supported format (`total N` and unknown lines give `None`).
pub fn parse_list_line(line: &str) -> Option<Parsed> {
    let now = Utc::now().naive_utc();
    parse_unix_with_now(line, now).or_else(|| parse_dos(line))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 3, 10).unwrap().and_hms_opt(12, 0, 0).unwrap()
    }

    fn ts(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> i64 {
        Utc.with_ymd_and_hms(y, mo, d, h, mi, s).unwrap().timestamp()
    }

    #[test]
    fn unix_list_lines() {
        let p = parse_unix_with_now("drwxr-xr-x    2 root     wheel        4096 Jan  5 12:34 my dir", now()).unwrap();
        assert_eq!(p.entry.name, "my dir");
        assert!(p.entry.is_dir && !p.entry.is_link);
        assert_eq!((p.entry.owner.as_str(), p.entry.group.as_str()), ("root", "wheel"));
        assert_eq!(p.entry.perms, "rwxr-xr-x");
        assert_eq!(p.entry.mtime, Some(ts(2026, 1, 5, 12, 34, 0)));

        // A date later in the year than "now" without a year belongs to last year.
        let p = parse_unix_with_now("-rw-r--r--   1 alice staff  123456 Dec 31 23:59 report.pdf", now()).unwrap();
        assert_eq!(p.entry.size, 123456);
        assert_eq!(p.entry.mtime, Some(ts(2025, 12, 31, 23, 59, 0)));

        let p = parse_unix_with_now("-rw-r--r--   1 alice staff  12 Mar  1  2019 old.txt", now()).unwrap();
        assert_eq!(p.entry.mtime, Some(ts(2019, 3, 1, 0, 0, 0)));

        let p = parse_unix_with_now("lrwxrwxrwx   1 root root  7 Feb  2 10:00 bin -> usr/bin", now()).unwrap();
        assert!(p.entry.is_link);
        assert_eq!(p.entry.name, "bin");
        assert_eq!(p.link_target.as_deref(), Some("usr/bin"));

        // No group column (some servers), and numeric ids.
        let p = parse_unix_with_now("-rw-r--r-- 1 ftp 5 Mar  1 09:00 a.txt", now()).unwrap();
        assert_eq!((p.entry.owner.as_str(), p.entry.group.as_str()), ("ftp", ""));
        let p = parse_unix_with_now("-rw-r--r-- 1 1000 1000 5 Mar  1 09:00  two  spaces ", now()).unwrap();
        assert_eq!(p.entry.name, " two  spaces ");
        assert_eq!(p.entry.owner, "1000");

        // ISO dates (ls --time-style=long-iso) and russh-sftp style long names.
        let p = parse_unix_with_now("-rw-r--r-- 1 u g 42 2024-07-08 09:10 iso.txt", now()).unwrap();
        assert_eq!(p.entry.mtime, Some(ts(2024, 7, 8, 9, 10, 0)));
        assert_eq!(p.entry.name, "iso.txt");
        let p = parse_unix_with_now("-rw-r--r-- 0 test test 13 Jan  1  1970 hello.txt", now()).unwrap();
        assert_eq!((p.entry.owner.as_str(), p.entry.name.as_str(), p.entry.size), ("test", "hello.txt", 13));

        assert!(parse_unix_with_now("total 48", now()).is_none());
        assert!(parse_unix_with_now("drwxr-xr-x 2 root root 4096 Jan  5 12:34 .", now()).is_none());
        assert!(parse_unix_with_now("drwxr-xr-x 2 root root 4096 Jan  5 12:34 ..", now()).is_none());
    }

    #[test]
    fn dos_list_lines() {
        let p = parse_dos("01-02-23  10:20AM       <DIR>          Program Files").unwrap();
        assert!(p.entry.is_dir);
        assert_eq!(p.entry.name, "Program Files");
        assert_eq!(p.entry.mtime, Some(ts(2023, 1, 2, 10, 20, 0)));
        let p = parse_dos("12-31-2022  11:05PM              1,234 notes.txt").unwrap();
        assert!(!p.entry.is_dir);
        assert_eq!(p.entry.size, 1234);
        assert_eq!(p.entry.mtime, Some(ts(2022, 12, 31, 23, 5, 0)));
        let p = parse_dos("07-04-24  12:15AM  77 midnight.log").unwrap();
        assert_eq!(p.entry.mtime, Some(ts(2024, 7, 4, 0, 15, 0)));
        assert!(parse_dos("garbage line here ok").is_none());
        assert_eq!(parse_list_line("01-02-23  10:20AM  <DIR>  x").unwrap().entry.name, "x");
    }

    #[test]
    fn mlsd_lines() {
        let p = parse_mlsd("type=dir;modify=20230101123456;perm=flcdmpe;UNIX.mode=0755;UNIX.owner=1000;UNIX.ownername=bob;UNIX.group=100;UNIX.groupname=users; my folder").unwrap();
        assert!(p.entry.is_dir);
        assert_eq!(p.entry.name, "my folder");
        assert_eq!(p.entry.mtime, Some(ts(2023, 1, 1, 12, 34, 56)));
        assert_eq!((p.entry.owner.as_str(), p.entry.group.as_str()), ("bob", "users"));
        assert_eq!(p.entry.perms, "rwxr-xr-x");

        let p = parse_mlsd("type=file;size=1024;modify=20240229235959.123;UNIX.mode=0644;UNIX.uid=0;UNIX.gid=0; a.bin").unwrap();
        assert_eq!(p.entry.size, 1024);
        assert_eq!(p.entry.mtime, Some(ts(2024, 2, 29, 23, 59, 59)));
        assert_eq!((p.entry.owner.as_str(), p.entry.perms.as_str()), ("0", "rw-r--r--"));

        let p = parse_mlsd("type=OS.unix=slink:/etc/target;size=11; link").unwrap();
        assert!(p.entry.is_link);
        assert_eq!(p.link_target.as_deref(), Some("/etc/target"));
        let p = parse_mlsd("Type=file;Size=5; spaced name ").unwrap();
        assert_eq!(p.entry.name, "spaced name ");

        assert!(parse_mlsd("type=cdir;modify=20230101123456; .").is_none());
        assert!(parse_mlsd("type=pdir;modify=20230101123456; ..").is_none());
        assert!(parse_mlsd("nonsense").is_none());
    }
}
