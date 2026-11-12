//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/DiscussionLayout.kt`.

use super::CommentId;
use crate::content::Nfc;

pub const RESERVED_COLLECTION_ROOT: &str = ".plainbase";
pub const COLLECTION_DIR: &str = "discussions";
pub const MARKER_NAME: &str = "discussion.md";
pub const MAX_MARKER_BYTES: usize = 524_288;
pub const MAX_COMMENT_BYTES: usize = 73_728;
pub const MAX_COMMENT_ENTRIES: usize = 1_000;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum EntryName {
    Marker,
    Comment(Comment),
}

/// Kotlin `EntryName.Comment`: a comment entry, named `<comment-id>.md`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Comment {
    pub id: CommentId,
}

impl Comment {
    pub fn file_name(&self) -> String {
        format!("{}.md", self.id.value())
    }

    pub fn cap(&self) -> usize {
        MAX_COMMENT_BYTES
    }
}

impl EntryName {
    pub fn file_name(&self) -> String {
        match self {
            EntryName::Marker => MARKER_NAME.to_owned(),
            EntryName::Comment(comment) => comment.file_name(),
        }
    }

    pub fn cap(&self) -> usize {
        match self {
            EntryName::Marker => MAX_MARKER_BYTES,
            EntryName::Comment(comment) => comment.cap(),
        }
    }

    pub fn parse(file_name: &str) -> Option<EntryName> {
        if file_name == MARKER_NAME {
            return Some(EntryName::Marker);
        }
        let id = CommentId::of(file_name.strip_suffix(".md")?)?;
        Some(EntryName::Comment(Comment { id }))
    }
}

/// Kotlin `Nfc.normalize(segment).equals(RESERVED_COLLECTION_ROOT, ignoreCase = true)`.
// hazard 4: the JVM compares UTF-16 units equal after upper-casing, or after upper- then lower-casing, so U+0130 and
// U+0131 match `i` and U+017F matches `s`. Against this ASCII target those are the only non-ASCII matches: a run of the
// compiled Kotlin over every BMP character at each of the ten positions accepted exactly the ASCII case pair (the dot
// alone at position 0), plus those three (JDK 25.0.2). A supplementary character never matches, so counting chars
// equals Kotlin's UTF-16 length check. NFC uses the pinned Unicode 16.0 tables (D7; see `Nfc`).
pub fn is_reserved_top_segment(segment: &str) -> bool {
    let normalized = Nfc::normalize(segment);
    normalized.chars().count() == RESERVED_COLLECTION_ROOT.len()
        && normalized
            .chars()
            .zip(RESERVED_COLLECTION_ROOT.chars())
            .all(|(c, target)| {
                c.eq_ignore_ascii_case(&target)
                    || matches!(
                        (target, c),
                        ('i', '\u{0130}' | '\u{0131}') | ('s', '\u{017F}')
                    )
            })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";

    // Not in the Kotlin suite.
    #[test]
    fn entry_names_parse_the_marker_and_canonical_comment_ids_only() {
        assert_eq!(EntryName::parse("discussion.md"), Some(EntryName::Marker));
        let comment = EntryName::parse(&format!("{ID}.md")).expect("a canonical comment id");
        assert_eq!(comment.file_name(), format!("{ID}.md"));
        assert_eq!(comment.cap(), MAX_COMMENT_BYTES);
        assert_eq!(EntryName::Marker.file_name(), "discussion.md");
        assert_eq!(EntryName::Marker.cap(), MAX_MARKER_BYTES);
        for refused in [
            "",
            ".md",
            ID,
            "Discussion.md",
            "discussion.MD",
            &format!("{ID}.MD"),
            &format!("{ID}.md.md"),
            &format!("{}.md", ID.to_ascii_uppercase()),
            &format!("{}.md", ID.replace('-', "")),
            "0197a3f2-8c4d-4e91-b3a2-4f8e9d1c6b5a.md",
        ] {
            assert_eq!(EntryName::parse(refused), None, "{refused:?}");
        }
    }

    // Not in the Kotlin suite. Expected values from the compiled Kotlin `isReservedTopSegment` on JDK 25.0.2.
    #[test]
    fn reserved_top_segments_match_the_jvm_case_folding() {
        let reserved = [
            ".plainbase",
            ".PLAINBASE",
            ".PlainBase",
            ".Plainbase",
            ".pla\u{0131}nbase",
            ".pla\u{0130}nbase",
            ".plainba\u{017F}e",
            ".plaI\u{0307}nbase",
        ];
        for segment in reserved {
            assert!(is_reserved_top_segment(segment), "{segment:?}");
        }
        let unreserved = [
            ".plainbase ",
            "plainbase",
            "..plainbase",
            ".plainbas",
            ".plainbasee",
            ".pla\u{0301}inbase",
            "\u{FF0E}plainbase",
            ".\u{1D29}lainbase",
            ".plainbas\u{00E9}",
            ".plainbas\u{0307}e",
            ".plainbase-notes",
            ".plain*",
            ".plainba\u{212A}e",
        ];
        for segment in unreserved {
            assert!(!is_reserved_top_segment(segment), "{segment:?}");
        }
        // The per-position sets the Kotlin run accepted over the whole BMP.
        let accepted: [&[char]; 10] = [
            &['.'],
            &['P', 'p'],
            &['L', 'l'],
            &['A', 'a'],
            &['I', 'i', '\u{0130}', '\u{0131}'],
            &['N', 'n'],
            &['B', 'b'],
            &['A', 'a'],
            &['S', 's', '\u{017F}'],
            &['E', 'e'],
        ];
        for (position, expected) in accepted.iter().enumerate() {
            let found: Vec<char> = (0..=0xFFFF_u32)
                .filter_map(char::from_u32)
                .filter(|&c| {
                    let mut segment: Vec<char> = RESERVED_COLLECTION_ROOT.chars().collect();
                    segment[position] = c;
                    is_reserved_top_segment(&segment.into_iter().collect::<String>())
                })
                .collect();
            assert_eq!(found, *expected, "position {position}");
        }
    }
}
