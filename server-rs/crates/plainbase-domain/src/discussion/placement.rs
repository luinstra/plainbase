//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/Placement.kt`.

use super::{EntryError, HeadingPath, ReanchorPage};

/// Maps byte offsets to one-based source lines and counts CR, LF, and CRLF lines.
#[derive(Debug)]
pub struct SourceLines;

/// The offset was past the end of the source bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("Failed requirement.")]
pub struct SourceLineOffsetError;

impl SourceLines {
    // A byte scan where CR, LF and CRLF each end one line; nothing here uses `str::lines`.
    // Kotlin's `'\r'.code.toByte()` is a signed byte with the same bits, compared only for equality.
    const CR: u8 = b'\r';
    const LF: u8 = b'\n';

    pub fn line_of(raw: &[u8], offset: usize) -> Result<i64, SourceLineOffsetError> {
        if offset > raw.len() {
            return Err(SourceLineOffsetError);
        }
        Ok(Self::line_at_bounded_offset(raw, offset))
    }

    fn line_at_bounded_offset(raw: &[u8], offset: usize) -> i64 {
        let mut line = 1;
        let mut index = 0;
        while index < offset {
            match raw[index] {
                Self::CR => {
                    let half_cr_lf =
                        index + 1 == offset && index + 1 < raw.len() && raw[index + 1] == Self::LF;
                    if !half_cr_lf {
                        line += 1;
                    }
                    index += if !half_cr_lf && index + 1 < offset && raw[index + 1] == Self::LF {
                        2
                    } else {
                        1
                    };
                }
                Self::LF => {
                    line += 1;
                    index += 1;
                }
                _ => index += 1,
            }
        }
        line
    }

    pub fn line_count(raw: &[u8]) -> i64 {
        let count = Self::line_at_bounded_offset(raw, raw.len());
        let ends_with_terminator = raw.last() == Some(&Self::CR) || raw.last() == Some(&Self::LF);
        1.max(count - i64::from(ends_with_terminator))
    }
}

/// A fallback location represented by a heading anchor or source line.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Placement {
    Heading { id: String },
    Line { line: i64 },
}

impl Placement {
    pub fn of(path: &HeadingPath, line: i64, page: &ReanchorPage) -> Result<Placement, EntryError> {
        if let Some(id) = page.unique_heading_id(path)? {
            return Ok(Placement::Heading { id: id.to_owned() });
        }
        Ok(Placement::Line {
            line: line.min(page.line_count()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discussion::{
        Anchor, AnchorMatch, AnchorSelection, Entry, MatchRange, Quote, QuoteCapture,
        QuoteCaptureFields, Reanchor,
    };
    use crate::page::Heading;

    fn old_path() -> HeadingPath {
        HeadingPath {
            entries: vec![Entry::new(1, "A").unwrap(), Entry::new(2, "Notes").unwrap()],
        }
    }

    fn heading(id: &str, level: i32, text: &str) -> Heading {
        Heading {
            id: id.to_owned(),
            level,
            text: text.to_owned(),
            byte_start: None,
            byte_end: None,
        }
    }

    #[test]
    fn a_heading_path_matching_twice_falls_back_to_the_line() {
        let headings = vec![
            heading("a", 1, "A"),
            heading("notes", 2, "Notes"),
            heading("a-1", 1, "A"),
            heading("notes-1", 2, "Notes"),
        ];
        let page = ReanchorPage::of(
            b"# A\n\n## Notes\n\nNew.\n\n# A\n\n## Notes\n\nOther.\n".to_vec(),
            headings,
        );
        assert_eq!(
            Placement::of(&old_path(), 5, &page).unwrap(),
            Placement::Line { line: 5 }
        );
    }

    #[test]
    fn a_heading_path_matching_once_places_at_the_heading() {
        let headings = vec![heading("a", 1, "A"), heading("notes", 2, "Notes")];
        let page = ReanchorPage::of(b"# A\n\n## Notes\n\nNew text.\n".to_vec(), headings);
        assert_eq!(
            Placement::of(&old_path(), 5, &page).unwrap(),
            Placement::Heading {
                id: "notes".to_owned()
            }
        );
    }

    #[test]
    fn placement_walks_headings_only_on_the_changed_arm() {
        let size = 10_000;
        let headings: Vec<Heading> = (0..size)
            .map(|index| match index {
                _ if index == size - 2 => heading("a", 1, "A"),
                _ if index == size - 1 => heading("notes", 2, "Notes"),
                _ => heading(&format!("section-{index}"), 1, &format!("Section {index}")),
            })
            .collect();
        let raw = b"# A\n\n## Notes\n\nquote\n".to_vec();
        let start = std::str::from_utf8(&raw).unwrap().find("quote").unwrap();
        let anchor = Anchor::Quote(Quote {
            content_hash: format!("sha256:{}", "0".repeat(64)),
            commit: None,
            capture: QuoteCapture::new(QuoteCaptureFields {
                quote: "quote".to_owned(),
                prefix: String::new(),
                suffix: String::new(),
                byte_start: start as i64,
                byte_end: (start + 5) as i64,
                body_start: 0,
                line: 4,
                selection: AnchorSelection::Narrowed,
                heading_path: old_path(),
            })
            .unwrap(),
        });

        assert_eq!(
            Reanchor::r#match(&anchor, &ReanchorPage::of(raw.clone(), headings.clone())).unwrap(),
            AnchorMatch::Exact {
                range: MatchRange {
                    byte_start: start,
                    byte_end: start + 5
                }
            }
        );

        let changed = b"# A\n\n## Notes\n\nnew text\n".to_vec();
        let changed_page = ReanchorPage::of(changed.clone(), headings.clone());
        assert_eq!(
            Reanchor::r#match(&anchor, &changed_page).unwrap(),
            AnchorMatch::Changed {
                placement: Placement::Heading {
                    id: "notes".to_owned()
                }
            }
        );

        // A heading with an invalid level makes a walk observable without a hook on every vector read.
        let mut unwalkable = headings.clone();
        unwalkable[0].level = 7;
        assert_eq!(
            Reanchor::r#match(&anchor, &ReanchorPage::of(raw.clone(), unwalkable.clone())).unwrap(),
            AnchorMatch::Exact {
                range: MatchRange {
                    byte_start: start,
                    byte_end: start + 5,
                }
            }
        );
        let shifted = [b"\n", raw.as_slice()].concat();
        assert_eq!(
            Reanchor::r#match(&anchor, &ReanchorPage::of(shifted, unwalkable)).unwrap(),
            AnchorMatch::Moved {
                range: MatchRange {
                    byte_start: start + 1,
                    byte_end: start + 6,
                }
            }
        );

        // Even after finding the target heading, the walk reads to the end to rule out duplicates.
        let mut late_invalid = headings;
        late_invalid[size - 3..].rotate_left(1);
        late_invalid[size - 1].level = 7;
        assert_eq!(
            Reanchor::r#match(&anchor, &ReanchorPage::of(changed, late_invalid)),
            Err(EntryError::Level)
        );
    }

    #[test]
    fn a_line_past_eof_is_clamped() {
        let page = ReanchorPage::of(b"Short.\n".to_vec(), Vec::new());
        assert_eq!(
            Placement::of(&HeadingPath::EMPTY, 9, &page).unwrap(),
            Placement::Line { line: 1 }
        );
    }

    #[test]
    fn out_of_bounds_source_line_offset_returns_error() {
        let error = SourceLines::line_of(b"a", 2).unwrap_err();
        assert_eq!(error, SourceLineOffsetError);
        assert_eq!(error.to_string(), "Failed requirement.");
    }

    #[test]
    fn line_numbers_follow_the_eol_grammar() {
        assert_eq!(SourceLines::line_of(b"a\r\nb", 3), Ok(2));
        assert_eq!(SourceLines::line_of(b"a\rb", 2), Ok(2));
        assert_eq!(SourceLines::line_of(b"a\nb", 2), Ok(2));
        assert_eq!(SourceLines::line_of(b"a\r\nb", 2), Ok(1));
        assert_eq!(SourceLines::line_of(&[0xEF, 0xBB, 0xBF, b'a'], 3), Ok(1));
        assert_eq!(SourceLines::line_count(&[]), 1);
        assert_eq!(SourceLines::line_count(b"a\n"), 1);
        assert_eq!(SourceLines::line_count(b"a\nb"), 2);
        assert_eq!(SourceLines::line_count(b"a\r\n"), 1);
    }

    #[test]
    fn an_empty_heading_path_never_places_at_a_heading() {
        let headings = vec![heading("a", 1, "A")];
        let page = ReanchorPage::of(b"# A\n\nText.\n".to_vec(), headings);
        assert_eq!(
            Placement::of(&HeadingPath::EMPTY, 4, &page).unwrap(),
            Placement::Line { line: 3 }
        );
    }
}
