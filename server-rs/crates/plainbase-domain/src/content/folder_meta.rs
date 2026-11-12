//! Port of `server/src/main/kotlin/com/plainbase/domain/content/FolderMeta.kt`.

use crate::kt;

/// Parsed `_folder.yaml` metadata for a content folder.
///
/// Four keys are known and honored:
///  - `title`: the human display title for the folder in the nav tree.
///  - `order`: an explicit sort key among siblings (lower sorts first); `None` orders by title.
///  - `slug`: a URL-segment override for this folder's canonical URL path; `None` derives the segment
///    from the folder name via the slugger.
///  - `description`: a one-line plaintext summary surfaced on the folder's landing card.
///
/// Unknown keys are ignored **with a warning log**: `_folder.yaml` is a deliberately tiny, four-key file,
/// not a general YAML document; an unknown key is almost always a typo or a future feature, and silently
/// dropping it would hide both.
///
/// `Default` is the Kotlin constructor's all-null defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct FolderMeta {
    pub title: Option<String>,
    pub order: Option<i32>,
    pub slug: Option<String>,
    pub description: Option<String>,
}

impl FolderMeta {
    /// The `source` Kotlin's `parse` uses when the caller names none.
    pub const DEFAULT_SOURCE: &str = "_folder.yaml";

    /// Parses the four known keys from a `_folder.yaml` body with a deliberately tiny line grammar, NOT a
    /// YAML engine (`_folder.yaml` only ever carries flat `key: value` scalars).
    ///
    /// Grammar: each non-blank, non-comment line is `key: value`. The key is the text before the first
    /// `:`; the value is the remainder, trimmed, with one optional layer of matching surrounding quotes
    /// stripped. Blank lines and `#` comment lines are skipped. A malformed `order` (non-integer) is
    /// treated as absent and warned. Unknown keys are ignored with a warning. `source` names the file for
    /// log context.
    pub fn parse(body: &str, source: &str) -> FolderMeta {
        let mut meta = FolderMeta::default();
        // hazard 6: Kotlin's `lineSequence` also splits on a bare CR; `kt::lines` matches it.
        // hazard 5: Kotlin's `trim` and `ifBlank` use the JDK whitespace set; `kt` matches it.
        for line in kt::lines(body) {
            let Some((key, value)) = Self::parse_entry(kt::trim(line), source) else {
                continue;
            };
            match key {
                "title" => meta.title = Some(value.to_owned()),
                "slug" => meta.slug = Some(value.to_owned()),
                "description" => {
                    meta.description = (!kt::is_blank(value)).then(|| value.to_owned());
                }
                // hazard 8: Kotlin `toIntOrNull` accepts every BMP decimal digit; `kt::to_int_or_null` matches it.
                "order" => match kt::to_int_or_null(value) {
                    None => tracing::warn!("Ignoring non-integer 'order' in {source}: '{value}'"),
                    Some(parsed) => meta.order = Some(parsed),
                },
                _ => tracing::warn!(
                    "Ignoring unknown key '{key}' in {source} (known keys: title, order, slug, description)"
                ),
            }
        }
        meta
    }

    fn parse_entry<'a>(line: &'a str, source: &str) -> Option<(&'a str, &'a str)> {
        if line.is_empty() || line.starts_with('#') {
            return None;
        }
        let Some(colon) = line.find(':') else {
            tracing::warn!("Ignoring malformed line in {source} (no ':'): '{line}'");
            return None;
        };
        // hazard 1: Kotlin's `indexOf` counts UTF-16 units and this is a byte offset; `:` is ASCII, so both
        // split the line at the same character.
        Some((
            kt::trim(&line[..colon]),
            Self::strip_quotes(kt::trim(&line[colon + 1..])),
        ))
    }

    /// Strips one layer of matching surrounding single or double quotes, if present.
    fn strip_quotes(value: &str) -> &str {
        // hazard 1: Kotlin's `length < 2` counts UTF-16 units, so it is measured the same way here. A quote
        // is one unit and one byte, so the byte slice removes exactly what Kotlin's `substring` removes.
        if kt::utf16_len(value) < 2 {
            return value;
        }
        for quote in ['"', '\''] {
            if value.starts_with(quote) && value.ends_with(quote) {
                return &value[1..value.len() - 1];
            }
        }
        value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(body: &str) -> FolderMeta {
        FolderMeta::parse(body, FolderMeta::DEFAULT_SOURCE)
    }

    #[test]
    fn parses_the_four_known_keys() {
        let meta = parse("title: Guides\norder: 1\nslug: guide\ndescription: Folder summary");
        assert_eq!(
            meta,
            FolderMeta {
                title: Some("Guides".to_owned()),
                order: Some(1),
                slug: Some("guide".to_owned()),
                description: Some("Folder summary".to_owned()),
            }
        );
    }

    #[test]
    fn missing_keys_default_to_null() {
        let meta = parse("title: API Reference\norder: 2\n");
        assert_eq!(meta.title.as_deref(), Some("API Reference"));
        assert_eq!(meta.order, Some(2));
        assert_eq!(meta.slug, None);
    }

    #[test]
    fn strips_matching_surrounding_quotes_from_values() {
        assert_eq!(
            parse("title: \"Quoted Title\"").title.as_deref(),
            Some("Quoted Title")
        );
        assert_eq!(
            parse("slug: 'release-notes'").slug.as_deref(),
            Some("release-notes")
        );
        assert_eq!(
            parse("description: \"Quoted desc\"").description.as_deref(),
            Some("Quoted desc")
        );
        // A single embedded quote is not a matching pair: left intact.
        assert_eq!(
            parse("title: it's fine").title.as_deref(),
            Some("it's fine")
        );
    }

    #[test]
    fn a_blank_description_collapses_to_null() {
        assert_eq!(parse("description:   ").description, None);
        assert_eq!(parse("description: \"\"").description, None);
    }

    #[test]
    fn ignores_unknown_keys_without_throwing() {
        let meta = parse("title: T\ncolor: blue\nhidden: true\n");
        assert_eq!(
            meta,
            FolderMeta {
                title: Some("T".to_owned()),
                order: None,
                slug: None,
                ..FolderMeta::default()
            }
        );
    }

    #[test]
    fn ignores_blank_lines_and_comments() {
        let meta = parse("# heading comment\n\ntitle: T\n\n# trailing\n");
        assert_eq!(meta.title.as_deref(), Some("T"));
    }

    #[test]
    fn non_integer_order_is_treated_as_absent() {
        assert_eq!(parse("order: not-a-number").order, None);
    }

    #[test]
    fn a_slug_round_trips_through_the_model() {
        let parsed = parse("title: API\norder: 2\nslug: api-ref\n");
        let rebuilt = FolderMeta {
            title: parsed.title.clone(),
            order: parsed.order,
            slug: parsed.slug.clone(),
            ..FolderMeta::default()
        };
        assert_eq!(rebuilt, parsed);
        assert_eq!(rebuilt.slug.as_deref(), Some("api-ref"));
    }

    // ---- behavior the Kotlin tests leave implicit, pinned from the Kotlin source ----

    #[test]
    fn order_accepts_what_kotlin_to_int_or_null_accepts() {
        // Expected values read from Kotlin 2.4.20 `toIntOrNull` on JDK 25.
        let order = |value: &str| parse(&format!("order: {value}")).order;
        assert_eq!(order("+7"), Some(7));
        assert_eq!(order("-0"), Some(0));
        assert_eq!(order("00012"), Some(12));
        assert_eq!(order("\u{0663}\u{0664}"), Some(34));
        assert_eq!(order("-\u{0661}"), Some(-1));
        assert_eq!(order("\u{FF11}\u{FF12}"), Some(12));
        assert_eq!(order("\u{0BE6}"), Some(0));
        assert_eq!(order("2147483647"), Some(i32::MAX));
        assert_eq!(order("-2147483648"), Some(i32::MIN));
        assert_eq!(order("000000000000000000002147483647"), Some(i32::MAX));
        for refused in [
            "+",
            "-",
            "2147483648",
            "-2147483649",
            "+-1",
            "0x1",
            "1_0",
            "\u{00B2}",
            "\u{2460}",
            "\u{19DA}",
            "\u{1D7CE}",
        ] {
            assert_eq!(order(refused), None, "{refused:?}");
        }
    }

    #[test]
    fn a_bad_order_keeps_an_earlier_good_one_and_later_keys_win() {
        let meta = parse("order: 3\norder: x\ntitle: A\ntitle: B\ndescription: d\ndescription:");
        assert_eq!(meta.order, Some(3));
        assert_eq!(meta.title.as_deref(), Some("B"));
        assert_eq!(meta.description, None);
    }

    #[test]
    fn lines_split_on_a_bare_cr_and_trim_uses_the_kotlin_whitespace_set() {
        let meta = parse("title: A\rslug: \u{001F}s\u{0085}\u{001C}\r\norder: 4");
        assert_eq!(meta.title.as_deref(), Some("A"));
        // U+001C to U+001F trim away in Kotlin; U+0085 does not.
        assert_eq!(meta.slug.as_deref(), Some("s\u{0085}"));
        assert_eq!(meta.order, Some(4));
    }

    #[test]
    fn key_and_value_split_at_the_first_colon_and_quotes_need_two_units() {
        let meta = parse(" slug : a:b \ntitle: \"\ndescription: \u{1F355}");
        assert_eq!(meta.slug.as_deref(), Some("a:b"));
        assert_eq!(meta.title.as_deref(), Some("\""));
        assert_eq!(meta.description.as_deref(), Some("\u{1F355}"));
        assert_eq!(parse("title: ''").title.as_deref(), Some(""));
        assert_eq!(parse("title: \"x'").title.as_deref(), Some("\"x'"));
        assert_eq!(parse("title:").title.as_deref(), Some(""));
    }
}
