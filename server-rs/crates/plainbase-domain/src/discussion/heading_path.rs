//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/HeadingPath.kt`.

use crate::page::Heading;

const MIN_HEADING_LEVEL: i32 = 1;
const MAX_HEADING_LEVEL: i32 = 6;

/// A heading hierarchy used as a fallback location; capture requires `byte_start` and ignores headings without it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HeadingPath {
    pub entries: Vec<Entry>,
}

/// Kotlin `HeadingPath.Entry`: one heading level and its text.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Entry {
    level: i32,
    text: String,
}

/// The `require` failure of `HeadingPath.Entry`, with the Kotlin message.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EntryError {
    /// The level is outside 1 to 6.
    #[error("Failed requirement.")]
    Level,
}

impl Entry {
    /// Kotlin throws `IllegalArgumentException` from `init`; this returns the error instead.
    // hazard 11: Kotlin throws; no main-code caller reaches it. DiscussionCodec.kt:486-489 builds entries only from
    // `headingPattern` (`^([1-6]) `, DiscussionCodec.kt:42), and `paths_of` below and `ReanchorPage::unique_heading_id`
    // build them from rendered headings, which are h1 to h6.
    pub fn new(level: i32, text: impl Into<String>) -> Result<Self, EntryError> {
        if !(MIN_HEADING_LEVEL..=MAX_HEADING_LEVEL).contains(&level) {
            return Err(EntryError::Level);
        }
        Ok(Self {
            level,
            text: text.into(),
        })
    }

    pub fn level(&self) -> i32 {
        self.level
    }

    pub fn text(&self) -> &str {
        &self.text
    }
}

impl HeadingPath {
    pub const EMPTY: HeadingPath = HeadingPath {
        entries: Vec::new(),
    };

    pub fn capture(headings: &[Heading], byte_start: usize) -> HeadingPath {
        let started = headings
            .iter()
            .filter(|heading| heading.byte_start.is_some_and(|it| it <= byte_start));
        Self::paths_of(started)
            .pop()
            .map_or(Self::EMPTY, |(path, _)| path)
    }

    pub fn paths_of<'a>(
        headings: impl IntoIterator<Item = &'a Heading>,
    ) -> Vec<(HeadingPath, String)> {
        let mut stack: Vec<Entry> = Vec::new();
        headings
            .into_iter()
            .map(|heading| {
                while stack.last().is_some_and(|it| it.level >= heading.level) {
                    stack.pop();
                }
                // hazard 11: Kotlin's `Entry` throws for a level outside 1 to 6 and no caller catches it. Rendered
                // headings are h1 to h6, so a failure here is a renderer bug.
                let entry = Entry::new(heading.level, heading.text.clone())
                    .expect("a rendered heading level is 1 to 6");
                stack.push(entry);
                (
                    HeadingPath {
                        entries: stack.clone(),
                    },
                    heading.id.clone(),
                )
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAW: &str = "# A\n\n## B\n\n### C\n\ntext\n\n## D\n\nmore\n";

    fn heading(
        id: &str,
        level: i32,
        text: &str,
        byte_start: Option<usize>,
        byte_end: Option<usize>,
    ) -> Heading {
        Heading {
            id: id.to_owned(),
            level,
            text: text.to_owned(),
            byte_start,
            byte_end,
        }
    }

    fn headings() -> Vec<Heading> {
        vec![
            heading("a", 1, "A", Some(0), Some(3)),
            heading("b", 2, "B", Some(5), Some(9)),
            heading("c", 3, "C", Some(11), Some(16)),
            heading("d", 2, "D", Some(24), Some(28)),
        ]
    }

    fn entry(level: i32, text: &str) -> Entry {
        Entry::new(level, text).unwrap()
    }

    #[test]
    fn nested_headings_form_the_path() {
        assert_eq!(
            HeadingPath::capture(&headings(), RAW.find("text").unwrap()),
            HeadingPath {
                entries: vec![entry(1, "A"), entry(2, "B"), entry(3, "C")]
            }
        );
    }

    #[test]
    fn a_sibling_heading_pops_deeper_levels() {
        assert_eq!(
            HeadingPath::capture(&headings(), RAW.find("more").unwrap()),
            HeadingPath {
                entries: vec![entry(1, "A"), entry(2, "D")]
            }
        );
    }

    #[test]
    fn a_quote_starting_on_a_heading_includes_it() {
        let headings = headings();
        assert_eq!(
            HeadingPath::capture(&headings, headings[1].byte_start.unwrap()),
            HeadingPath {
                entries: vec![entry(1, "A"), entry(2, "B")]
            }
        );
    }

    #[test]
    fn a_heading_after_the_quote_is_excluded() {
        assert_eq!(
            HeadingPath::capture(&headings(), 3),
            HeadingPath {
                entries: vec![entry(1, "A")]
            }
        );
    }

    #[test]
    fn duplicate_heading_texts_keep_distinct_ids() {
        let duplicates = [
            heading("a", 1, "A", None, None),
            heading("a-1", 1, "A", None, None),
        ];
        let paths = HeadingPath::paths_of(&duplicates);
        assert_eq!(
            paths.iter().map(|(_, id)| id.as_str()).collect::<Vec<_>>(),
            ["a", "a-1"]
        );
        assert_eq!(paths[0].0, paths[1].0);
    }

    #[test]
    fn heading_path_levels_are_valid() {
        // The Kotlin test expects a thrown IllegalArgumentException; here the error is a value.
        assert_eq!(Entry::new(0, "A"), Err(EntryError::Level));
        assert_eq!(Entry::new(7, "A"), Err(EntryError::Level));
    }
}
