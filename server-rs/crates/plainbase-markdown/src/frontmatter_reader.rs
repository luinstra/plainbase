//! Port of `server/src/main/kotlin/com/plainbase/frameworks/markdown/FrontmatterReader.kt`.

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::kt;
use plainbase_domain::page::{
    Detection, Frontmatter, FrontmatterBlock, FrontmatterParser, FrontmatterValue, Scalar,
    StringList,
};

/// Extracts the documented scalar/list subset only from the authoritative detector's block region.
/// The body never enters the value parser, so the reader and renderer share one boundary grammar.
/// The flexmark metadata visitor's acceptance is reproduced here, then filtered against column-zero
/// keys: its permissive nested keys must be dropped with a per-page warning, while the page renders.
/// Identity detection remains the patcher's independent line grammar.
#[derive(Debug)]
pub struct FrontmatterReader;

impl FrontmatterParser for FrontmatterReader {
    fn parse(&self, source: &[u8]) -> Frontmatter {
        self.read(source, FrontmatterBlock::detect(source))
    }
}

impl FrontmatterReader {
    /// Reads the detected block, or returns the empty map when no block is present.
    pub fn read(&self, source: &[u8], detection: Detection) -> Frontmatter {
        let Detection::Present(block) = detection else {
            return Frontmatter::empty();
        };
        let inner = kt::decode_to_string(&source[block.inner_start..block.inner_end]);
        // Derive legitimate keys from the block itself, never from the more permissive visitor.
        // hazard 6: Kotlin splits this scan on LF only and removes trailing CR, not bare-CR lines.
        // hazard 3: LinkedHashSet preserves key insertion order, as does IndexSet.
        let supported: IndexSet<&str> = inner.split('\n').filter_map(supported_key).collect();
        let mut values = IndexMap::new();
        for (key, raw) in extension_entries(&inner) {
            if supported.contains(key.as_str()) {
                values.insert(key, to_value(&raw));
            } else {
                tracing::warn!(
                    "frontmatter key '{key}' is outside the supported subset (§C2) \u{2014} dropped"
                );
            }
        }
        Frontmatter { values }
    }
}

fn supported_key(line: &str) -> Option<&str> {
    let trimmed_right = line.trim_end_matches('\r');
    // hazard 1: all offsets are internal byte boundaries at ASCII colons, never UTF-16 wire offsets.
    let colon = trimmed_right.find(':')?;
    let after_colon = &trimmed_right[colon + 1..];
    // hazard 5: Kotlin trim includes U+001C..U+001F and excludes NEL.
    let value = kt::trim(after_colon);
    // Indented lines (nested-map members, block-list items) are never keys, so a nested key the
    // visitor leaks, such as `name` under `author:`, is absent here and gets dropped with a warning.
    if line.starts_with([' ', '\t', '#'])
        || colon == 0
        // The colon must terminate the key, so key:value does not qualify.
        || (!after_colon.is_empty() && !after_colon.starts_with([' ', '\t']))
        // Block scalars, anchors, aliases and tags are outside the supported subset.
        || value.starts_with(['|', '>', '&', '*', '!'])
    {
        None
    } else {
        Some(&trimmed_right[..colon])
    }
}

/// The yaml-front-matter extension alone sees the rewrapped detector region, never the raw head.
/// These are its metadata/list/literal and closer regexes, not a general YAML parser. In particular,
/// ordinary continuation lines and comments do not fold into scalars. The generated JVM dump pins
/// this acceptance through the whole reader's output, after subset filtering and value conversion.
fn extension_entries(inner: &str) -> IndexMap<String, Vec<String>> {
    // flexmark replaces NUL in the parser's sequence, but subset scanning sees the original text.
    let normalized = inner.replace('\0', "\u{FFFD}");
    // hazard 3: visitor.data and the resulting Frontmatter are LinkedHashMaps. IndexMap replacement
    // keeps the first insertion position but takes the last duplicate's complete value list.
    let mut entries: IndexMap<String, Vec<String>> = IndexMap::new();
    let mut current = None;
    let mut literal = false;
    // hazard 6: flexmark splits CRLF, LF and bare CR, unlike the supported-key LF-only scan.
    let mut lines = kt::lines(&normalized).peekable();
    while let Some(line) = lines.next() {
        // The rewrapped closer occupies the next line, not a trailing empty continuation.
        if line.is_empty() && lines.peek().is_none() {
            break;
        }
        if extension_closer(line) {
            // An inner `--- x` closes flexmark early even though the detector admits it as content.
            break;
        }
        if let Some((key, value)) = extension_metadata(line) {
            literal = value == "|";
            let raw = if literal || value.is_empty() {
                Vec::new()
            } else {
                vec![value.to_owned()]
            };
            entries.insert(key.to_owned(), raw);
            current = Some(key);
        } else if let Some(raw) = current.and_then(|key| entries.get_mut(key)) {
            if literal {
                if let Some(value) = extension_capture(line) {
                    // flexmark's BasedSequence.trim uses SP, TAB, CR and LF, not Kotlin trim.
                    let value = value.trim_matches([' ', '\t', '\r', '\n']);
                    if let Some(previous) = raw.first_mut() {
                        previous.push('\n');
                        previous.push_str(value);
                    } else {
                        raw.push(value.to_owned());
                    }
                }
            } else {
                let unindented = line.trim_start_matches(' ');
                if unindented.len() < line.len()
                    && let Some(value) = unindented.strip_prefix('-').and_then(extension_capture)
                {
                    raw.push(value.to_owned());
                }
            }
        }
    }
    entries
}

fn extension_metadata(line: &str) -> Option<(&str, &str)> {
    let unindented = line.trim_start_matches(' ');
    if line.len() - unindented.len() > 3 {
        return None;
    }
    let colon = unindented.find(':')?;
    let key = &unindented[..colon];
    // hazard 7: Java's whole-line metadata regex accepts only this ASCII key alphabet.
    if key.is_empty()
        || !key
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
    {
        return None;
    }
    Some((key, extension_capture(&unindented[colon + 1..])?))
}

fn extension_capture(value: &str) -> Option<&str> {
    // hazard 7: Java's default \s is ASCII, and dot excludes NEL, LS and PS as well as CR/LF.
    let value = value.trim_start_matches([' ', '\t', '\n', '\u{000B}', '\u{000C}', '\r']);
    (!value.contains(['\n', '\r', '\u{0085}', '\u{2028}', '\u{2029}'])).then_some(value)
}

fn extension_closer(line: &str) -> bool {
    let Some(rest) = line
        .strip_prefix("---")
        .or_else(|| line.strip_prefix("..."))
    else {
        return false;
    };
    rest.is_empty()
        || (rest.starts_with([' ', '\t', '\n', '\u{000B}', '\u{000C}', '\r'])
            && extension_capture(rest).is_some())
}

fn to_value(raw: &[String]) -> FrontmatterValue {
    match raw {
        [] => scalar(String::new()),
        [single] => flow_list(single).unwrap_or_else(|| scalar(strip_quotes(single))),
        many => FrontmatterValue::StringList(StringList {
            values: many.iter().map(|value| strip_quotes(value)).collect(),
        }),
    }
}

fn scalar(value: String) -> FrontmatterValue {
    FrontmatterValue::Scalar(Scalar { value })
}

fn flow_list(value: &str) -> Option<FrontmatterValue> {
    // The extension hands a flow list back as one raw `[a, b]` string, so the flow syntax is split
    // here, quote-aware so a quoted comma like `["a, b", c]` is not mis-split.
    // hazard 5: the flow-list boundary and each item use Kotlin's whitespace set.
    let trimmed = kt::trim(value);
    let inner = kt::trim(trimmed.strip_prefix('[')?.strip_suffix(']')?);
    let values = if inner.is_empty() {
        Vec::new()
    } else {
        split_top_level(inner)
            .into_iter()
            .map(|item| strip_quotes(kt::trim(item)))
            .collect()
    };
    Some(FrontmatterValue::StringList(StringList { values }))
}

fn split_top_level(inner: &str) -> Vec<&str> {
    let mut items = Vec::new();
    let mut quote = None;
    let mut start = 0;
    // hazard 1: ASCII quote/comma decisions are identical over UTF-16 units and Unicode scalars;
    // internal byte boundaries preserve complete supplementary characters without wire offsets.
    for (at, c) in inner.char_indices() {
        if let Some(open) = quote {
            if c == open {
                quote = None;
            }
        } else if matches!(c, '"' | '\'') {
            quote = Some(c);
        } else if c == ',' {
            items.push(&inner[start..at]);
            start = at + 1;
        }
    }
    // An unbalanced quote abandons splitting, keeping the whole interior as one unmangled item.
    if quote.is_some() {
        return vec![inner];
    }
    items.push(&inner[start..]);
    items
}

fn strip_quotes(value: &str) -> String {
    // hazard 1: only paired ASCII quotes are sliced; an unquoted astral character stays whole.
    if value.len() >= 2 {
        if let Some(inner) = value.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
            // flexmark leaves quotes and escapes literal. Decode the writer's double-quote escapes
            // here so create-composed title/slug values round-trip byte-faithfully.
            return unescape_double_quoted(inner);
        }
        if let Some(inner) = value.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')) {
            // Single-quoted YAML has no backslash escapes in this reader's subset.
            return inner.to_owned();
        }
    }
    value.to_owned()
}

fn unescape_double_quoted(inner: &str) -> String {
    // hazard 1: preserve non-ASCII scalars; the only two-unit advances consume ASCII escape pairs.
    let mut chars = inner.chars().peekable();
    let mut out = String::with_capacity(inner.len());
    while let Some(c) = chars.next() {
        if c == '\\' {
            let decoded = match chars.peek() {
                Some('"') => Some('"'),
                Some('\\') => Some('\\'),
                Some('n') => Some('\n'),
                Some('r') => Some('\r'),
                Some('t') => Some('\t'),
                _ => None,
            };
            if let Some(decoded) = decoded {
                out.push(decoded);
                chars.next();
                continue;
            }
        }
        // Unknown escapes remain verbatim, the inverse of only the escapes the composer emits.
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(source: &str) -> Frontmatter {
        FrontmatterReader.parse(source.as_bytes())
    }

    fn fixture(path: &str) -> Frontmatter {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../fixtures/demo-docs")
            .join(path);
        FrontmatterReader.parse(&std::fs::read(path).unwrap())
    }

    fn list(values: &[&str]) -> FrontmatterValue {
        FrontmatterValue::StringList(StringList {
            values: values.iter().map(|s| (*s).to_owned()).collect(),
        })
    }

    #[test]
    fn full_5_2_schema_deploy_guide_md_scalars_a_flow_list_and_unknown_keys_preserved() {
        let fm = fixture("guides/deploy-guide.md");
        assert_eq!(fm.scalar("title"), Some("Deploy Guide"));
        assert_eq!(fm.scalar("slug"), Some("deploy-guide"));
        // Unknown schema keys must still survive verbatim.
        assert_eq!(fm.scalar("owner"), Some("ops"));
        assert_eq!(fm.get("tags"), Some(&list(&["infra", "guide"])));
        assert_eq!(
            fm.get("redirect_from"),
            Some(&list(&["/old/deployment.md"]))
        );
    }

    #[test]
    fn flow_list_a_b_parses_to_a_string_list() {
        let fm = parse("---\ntags: [alpha, beta, gamma]\n---\n# B\n");
        assert_eq!(fm.get("tags"), Some(&list(&["alpha", "beta", "gamma"])));
    }

    #[test]
    fn block_list_item_lines_parses_to_a_string_list() {
        let fm = parse("---\ntags:\n  - alpha\n  - beta\n---\n# B\n");
        assert_eq!(fm.get("tags"), Some(&list(&["alpha", "beta"])));
    }

    #[test]
    fn quoted_scalars_have_matching_quotes_stripped_double_and_single() {
        let fm = parse("---\ntitle: \"hello world\"\nname: 'jane doe'\n---\n# B\n");
        assert_eq!(fm.scalar("title"), Some("hello world"));
        assert_eq!(fm.scalar("name"), Some("jane doe"));
    }

    #[test]
    fn no_frontmatter_block_no_frontmatter_md_yields_the_empty_frontmatter() {
        assert_eq!(fixture("notes/no-frontmatter.md"), Frontmatter::empty());
    }

    #[test]
    fn unknown_keys_are_preserved_the_map_is_whatever_was_parsed_not_a_fixed_schema() {
        let fm = parse("---\ncustom_thing: yes\nanother: 42\n---\n# B\n");
        assert_eq!(fm.scalar("custom_thing"), Some("yes"));
        assert_eq!(fm.scalar("another"), Some("42"));
    }

    #[test]
    fn shallow_nested_map_leaks_no_nested_key_author_then_name_keeps_neither_out_of_subset_value() {
        let fm = parse("---\nauthor:\n  name: Jane\n  email: jane@x.test\n---\n# B\n");
        assert_eq!(fm.get("name"), None);
        assert_eq!(fm.get("email"), None);
        // The nested map's parent has no scalar content; only its empty value survives.
        assert_eq!(fm.get("author"), Some(&scalar(String::new())));
    }

    #[test]
    fn a_block_scalar_value_desc_is_outside_the_subset_and_dropped() {
        let fm = parse("---\ntitle: ok\ndesc: |\n  line one\n  line two\n---\n# B\n");
        assert_eq!(fm.scalar("title"), Some("ok"));
        assert_eq!(fm.get("desc"), None);
    }

    #[test]
    fn an_anchored_value_base_a_x_is_outside_the_subset_and_dropped() {
        let fm = parse("---\ntitle: ok\nbase: &anchor value\n---\n# B\n");
        assert_eq!(fm.scalar("title"), Some("ok"));
        assert_eq!(fm.get("base"), None);
    }

    #[test]
    fn flow_list_with_a_quoted_comma_a_b_c_is_not_mis_split() {
        let fm = parse("---\ntags: [\"a, b\", c]\n---\n# B\n");
        assert_eq!(fm.get("tags"), Some(&list(&["a, b", "c"])));
    }

    #[test]
    fn single_item_block_list_collapses_to_a_scalar_documented_list_shape_wobble() {
        // The visitor erases the list shape; consumers must accept scalar-or-list.
        let fm = parse("---\ntags:\n  - solo\n---\n# B\n");
        assert_eq!(fm.get("tags"), Some(&scalar("solo".to_owned())));
    }

    #[test]
    fn a_two_item_flow_list_of_the_same_key_yields_a_string_list_the_diverging_shape() {
        let fm = parse("---\ntags: [solo, second]\n---\n# B\n");
        assert_eq!(fm.get("tags"), Some(&list(&["solo", "second"])));
    }

    #[test]
    fn inner_x_line_closes_the_re_wrapped_value_parse_early_documented_degradation() {
        // The authoritative detector includes `after`, but flexmark's lenient closer drops it.
        let fm = parse("---\nbefore: 1\n--- x\nafter: 2\n---\n# B\n");
        assert_eq!(fm.scalar("before"), Some("1"));
        assert_eq!(fm.get("after"), None);
    }

    #[test]
    fn crlf_in_a_scalar_value_extracts_cleanly_no_stray_r_in_the_value() {
        let fm = parse("---\r\ntitle: Carriage\r\nslug: cr\r\n---\r\n# B\r\n");
        assert_eq!(fm.scalar("title"), Some("Carriage"));
        assert_eq!(fm.scalar("slug"), Some("cr"));
    }

    #[test]
    fn duplicate_keys_last_value_wins() {
        let fm = parse("---\ntitle: first\ntitle: second\n---\n# B\n");
        assert_eq!(fm.scalar("title"), Some("second"));
    }

    #[test]
    fn reader_half_of_bridge_inputs() {
        assert_eq!(
            parse("--- \n\ntitle: Not Frontmatter\n\n# Body\n"),
            Frontmatter::empty()
        );
        let fm = parse("---\ntitle: Dotted Close\nslug: dotted\n...\n\n# Body\n");
        assert!(fm.values.contains_key("title"));
        assert_eq!(fm.scalar("title"), Some("Dotted Close"));
        assert_eq!(fm.scalar("slug"), Some("dotted"));
        assert_eq!(
            parse("\u{feff}---\ntitle: With BOM\n---\n\n# Body\n").scalar("title"),
            Some("With BOM")
        );
    }

    #[test]
    fn reader_projection_of_okf_interop_fixtures() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../server/src/test/resources/okf-documents");
        for (name, expected_type) in [
            ("minimal.md", "Reference"),
            ("crlf.md", "Reference"),
            ("bom.md", "Reference"),
            ("rich.md", "Operational Note"),
            ("typed-log.md", "History"),
            ("dotted-closer.md", "Reference"),
        ] {
            let fm = FrontmatterReader.parse(&std::fs::read(root.join(name)).unwrap());
            assert_eq!(fm.scalar("type"), Some(expected_type), "{name}");
            if name == "rich.md" {
                assert_eq!(fm.scalar("title"), Some("Recovery notes"));
                assert!(!fm.values.contains_key("by"));
                assert!(!fm.values.contains_key("nested"));
            }
        }
    }

    #[test]
    fn reader_projection_without_identity() {
        let fm = parse("---\ntitle: Draft\n---\n\n# Draft\n\nbody\n");
        assert_eq!(fm.scalar("id"), None);
    }

    #[test]
    fn duplicate_replacement_preserves_order_and_key_level_subset_filtering() {
        let fm = parse("---\nz: first\na: other\nz:last\n---\n");
        assert_eq!(
            fm.values.keys().map(String::as_str).collect::<Vec<_>>(),
            ["z", "a"]
        );
        // The earlier supported occurrence admits the key even when its last occurrence is not.
        assert_eq!(fm.scalar("z"), Some("last"));
        let fm = parse("---\na: first\na: |\n  one\n  two\n---\n");
        assert_eq!(fm.scalar("a"), Some("one\ntwo"));
    }

    #[test]
    fn flow_list_edges_and_escapes_keep_the_readers_literal_semantics() {
        let fm = parse(concat!(
            "---\nempty: []\ntrailing: [a,]\nunbalanced: [\"a, b]\n",
            "double: \"😀\\\"\\\\\\n\\r\\t\\q\"\nsingle: '😀\\n'\n---\n"
        ));
        assert_eq!(fm.get("empty"), Some(&list(&[])));
        assert_eq!(fm.get("trailing"), Some(&list(&["a", ""])));
        assert_eq!(fm.get("unbalanced"), Some(&list(&["\"a, b"])));
        assert_eq!(fm.scalar("double"), Some("😀\"\\\n\r\t\\q"));
        assert_eq!(fm.scalar("single"), Some("😀\\n"));
    }

    #[test]
    fn plain_continuations_comments_no_space_colons_and_bare_cr_are_not_general_yaml() {
        let fm = parse("---\na: first # literal comment\n  second\nb:no-space\nc: ok\n---\n");
        assert_eq!(fm.scalar("a"), Some("first # literal comment"));
        assert_eq!(fm.get("b"), None);
        assert_eq!(fm.scalar("c"), Some("ok"));
        let fm = parse("---\ra: first\rb: second\r---\r");
        assert_eq!(fm.scalar("a"), Some("first"));
        // Kotlin's supported-key scan uses LF, so the second bare-CR key is not admitted.
        assert_eq!(fm.get("b"), None);
    }

    #[test]
    fn kotlin_whitespace_and_utf8_replacement_are_preserved() {
        let fm = parse("---\na: [\u{001c}😀\u{001f}, \u{00a0}é\u{00a0}]\n---\n");
        assert_eq!(fm.get("a"), Some(&list(&["😀", "é"])));
        let fm = FrontmatterReader.parse(b"---\na: \xed\xa0\x80\n---\n");
        assert_eq!(fm.scalar("a"), Some("\u{fffd}"));
        assert_eq!(parse("---\na: \u{0085}\n---\n").get("a"), None);
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    fn unhex(value: &str) -> Vec<u8> {
        value
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }

    #[test]
    fn generated_kotlin_flexmark_oracle_matches_values_shapes_and_order() {
        let corpus = std::fs::read_to_string(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/frontmatter-oracle.tsv"),
        )
        .unwrap();
        let mut count = 0;
        for row in corpus
            .split('\n')
            .filter(|row| !row.is_empty() && !row.starts_with('#'))
        {
            let mut columns = row.split('\t');
            let id = columns.next().unwrap();
            let source = unhex(columns.next().unwrap());
            let expected = columns.next().unwrap();
            assert!(columns.next().is_none());
            let actual = FrontmatterReader
                .parse(&source)
                .values
                .iter()
                .map(|(key, value)| {
                    let encoded = match value {
                        FrontmatterValue::Scalar(s) => format!("S:{}", hex(s.value.as_bytes())),
                        FrontmatterValue::StringList(l) => format!(
                            "L:{}:{}",
                            l.values.len(),
                            l.values
                                .iter()
                                .map(|v| hex(v.as_bytes()))
                                .collect::<Vec<_>>()
                                .join(",")
                        ),
                    };
                    format!("{}:{encoded}", hex(key.as_bytes()))
                })
                .collect::<Vec<_>>()
                .join(";");
            assert_eq!(
                actual,
                expected,
                "oracle case {id}: {:?}",
                kt::decode_to_string(&source)
            );
            count += 1;
        }
        assert_eq!(count, 6306);
    }
}
