//! Keeps URL and email autolink scans linear with cached domain intervals.
#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )
)]

use plainbase_domain::compat;
use std::ops::Range;

pub(crate) struct Autolink {
    pub range: Range<usize>,
    pub prefix: &'static str,
}

#[derive(Default)]
struct DomainRun {
    run_start: usize,
    end: usize,
    trimmed: usize,
    last_dot: Option<usize>,
    previous_dot: Option<usize>,
    underscore: Option<usize>,
    empty: Option<usize>,
}

impl DomainRun {
    fn read(&mut self, bytes: &[u8], start: usize) {
        if self.run_start <= start && start < self.end {
            return;
        }
        *self = Self::default();
        self.run_start = start;
        self.end = start;
        let mut previous = b'.';
        while let Some(&b) = bytes.get(self.end) {
            if !b.is_ascii_alphanumeric() && !matches!(b, b'_' | b'-' | b'.') {
                break;
            }
            if b == b'.' {
                if previous == b'.' {
                    self.empty = Some(self.end);
                }
                self.previous_dot = self.last_dot;
                self.last_dot = Some(self.end);
            } else {
                self.trimmed = self.end + 1;
                if b == b'_' {
                    self.underscore = Some(self.end);
                }
            }
            previous = b;
            self.end += 1;
        }
        // Trailing punctuation does not belong to the domain or its last two labels.
        if self.trimmed < self.end {
            self.last_dot = None;
            self.previous_dot = None;
            self.empty = None;
            let mut previous = b'.';
            for (i, &b) in bytes.iter().enumerate().take(self.trimmed).skip(start) {
                if b == b'.' {
                    if previous == b'.' {
                        self.empty = Some(i);
                    }
                    self.previous_dot = self.last_dot;
                    self.last_dot = Some(i);
                }
                previous = b;
            }
        }
    }

    fn valid(&self, start: usize, email: bool, bytes: &[u8]) -> bool {
        self.last_dot
            .is_some_and(|dot| dot > start && dot + 1 < self.trimmed)
            && !self.empty.is_some_and(|i| i >= start)
            && if email {
                bytes
                    .get(self.trimmed.saturating_sub(1))
                    .is_some_and(u8::is_ascii_alphanumeric)
            } else {
                !self.underscore.is_some_and(|i| {
                    i >= self.previous_dot.map_or(start, |dot| (dot + 1).max(start))
                })
            }
    }
}

pub(crate) fn find(text: &str) -> Vec<Autolink> {
    let bytes = text.as_bytes();
    let mut found = Vec::new();
    let (mut cursor, mut local_end) = (0, 0);
    let mut domain = DomainRun::default();
    while cursor < bytes.len() {
        let tail = text.get(cursor..).unwrap_or_default();
        let boundary = cursor == 0
            || text
                .get(..cursor)
                .and_then(|prefix| prefix.chars().next_back())
                .is_some_and(|c| compat::is_whitespace(c) || matches!(c, '*' | '_' | '~' | '('));
        let prefix = if boundary {
            [("https://", ""), ("http://", ""), ("www.", "http://")]
                .into_iter()
                .find(|(prefix, _)| {
                    tail.get(..prefix.len())
                        .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
                })
        } else {
            None
        };
        if let Some((prefix, href_prefix)) = prefix {
            let start = cursor + prefix.len();
            domain.read(bytes, start);
            if domain.valid(start, false, bytes) {
                let mut end = domain.end;
                while let Some(c) = text.get(end..).and_then(|rest| rest.chars().next()) {
                    if compat::is_whitespace(c) || c == '<' {
                        break;
                    }
                    end += c.len_utf8();
                }
                end = trim(text, cursor, end);
                found.push(Autolink {
                    range: cursor..end,
                    prefix: href_prefix,
                });
                cursor = end;
                continue;
            }
        }
        if cursor >= local_end && bytes.get(cursor).is_some_and(|b| local(*b)) {
            local_end = cursor;
            while bytes.get(local_end).is_some_and(|b| local(*b)) {
                local_end += 1;
            }
            if bytes.get(local_end) == Some(&b'@') {
                let start = local_end + 1;
                domain.read(bytes, start);
                if domain.valid(start, true, bytes) {
                    found.push(Autolink {
                        range: cursor..domain.trimmed,
                        prefix: "mailto:",
                    });
                    cursor = domain.trimmed;
                    continue;
                }
            }
        }
        cursor += 1;
    }
    found
}

fn local(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b".+_-".contains(&b)
}

fn trim(text: &str, start: usize, mut end: usize) -> usize {
    let candidate = text.get(start..end).unwrap_or_default();
    let mut excess = candidate
        .bytes()
        .filter(|b| *b == b')')
        .count()
        .saturating_sub(candidate.bytes().filter(|b| *b == b'(').count());
    loop {
        match text.as_bytes().get(end.saturating_sub(1)) {
            Some(b'?' | b'!' | b'.' | b',' | b':' | b'*' | b'_' | b'~') if end > start => end -= 1,
            Some(b')') if end > start && excess > 0 => {
                end -= 1;
                excess -= 1;
            }
            Some(b';') => {
                let suffix = text.get(start..end).unwrap_or_default();
                if let Some(amp) = suffix.rfind('&')
                    && suffix.get(amp + 1..suffix.len() - 1).is_some_and(|name| {
                        !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric())
                    })
                {
                    end = start + amp;
                } else {
                    break;
                }
            }
            _ => break,
        }
    }
    end
}
