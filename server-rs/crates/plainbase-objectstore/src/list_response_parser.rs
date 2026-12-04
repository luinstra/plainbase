//! Extracts objects and continuation tokens from S3 ListObjectsV2 responses.

use plainbase_domain::compat;
use roxmltree::{Document, Node};

use crate::ObjectStoreException;

/// Extracts ListObjectsV2 fields. Keys remain URL-encoded because the consumer owns decoding.
/// Load-bearing fields are unambiguous; Size alone is advisory and cannot refuse a valid document.
#[derive(Debug)]
pub struct ListResponseParser;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Listing {
    pub contents: Vec<Entry>,
    pub is_truncated: bool,
    pub next_continuation_token: Option<String>,
}

/// The raw key and opaque ETag, including any quotes returned by the provider.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Entry {
    pub key: String,
    pub etag: String,
    /// Declared bytes shape pre-fetch packing only. Fetch loops must enforce budgets over actual
    /// received bytes, so a lying or absent declaration cannot weaken the memory bound.
    pub size: Option<i64>,
}

impl ListResponseParser {
    // The application handles hydrate failures by exiting with status 1.
    // Keep ObjectStoreException for callers, rather than panicking or erasing the capability error.
    pub fn parse(xml: &str) -> Result<Listing, ObjectStoreException> {
        // The input is already decoded text, so a literal BOM counts as content before the root.
        if xml.starts_with('\u{FEFF}') {
            return Err(refuse("character data outside the root element"));
        }
        // XML normalizes literal CRLF and lone CR to LF before parsing, while a `&#xD;`
        // reference still decodes to CR. roxmltree leaves a literal CR raw next to a reference.
        let xml = xml.replace("\r\n", "\n").replace('\r', "\n");
        // The parser accepts valid comments, CDATA, processing instructions, attributes and Unicode
        // names. It validates matching tags, a single root, unique quoted attributes, and legal names
        // and characters throughout the document. S3 uses only the default namespace, so reject
        // unbound or empty prefixes, names with two colons, misuse of reserved prefixes, and duplicate
        // expanded attribute names. The parser accepts unchecked `standalone` and `encoding` values,
        // `encoding`-prefixed declaration attributes, processing instructions with no space after
        // the target or a reserved `xml` target outside the declaration, and duplicate default
        // namespace declarations. None of these forms changes extracted field values.
        // DTDs stay disabled because listing fields need no declarations or external entity resolution.
        // XML names and hex digits follow XML grammar without Unicode case folding.
        let document =
            Document::parse(&xml).map_err(|failure| refuse(cap(&failure.to_string())))?;
        require_xml_1_0(&xml)?;
        require_scalar_references(&document)?;
        require_named_prefixes(&document)?;
        let mut contents = Vec::new();
        for block in document
            .descendants()
            .filter(|node| named(*node, "Contents"))
        {
            if block
                .ancestors()
                .skip(1)
                .any(|node| named(node, "Contents"))
            {
                return Err(refuse("nested <Contents> block"));
            }
            contents.push(Entry {
                key: required_text(block.descendants().skip(1), "Key")?,
                etag: required_text(block.descendants().skip(1), "ETag")?,
                size: size_of(block),
            });
        }

        // Pagination is outside every Contents block, so a hostile key cannot impersonate state.
        let top_level = || {
            document.descendants().filter(|node| {
                !node
                    .ancestors()
                    .skip(1)
                    .any(|ancestor| named(ancestor, "Contents"))
            })
        };
        let is_truncated = match required_text(top_level(), "IsTruncated")?.as_str() {
            "true" => true,
            "false" => false,
            value => {
                return Err(refuse(format!(
                    "unexpected <IsTruncated> value '{}'",
                    cap(value)
                )));
            }
        };
        let next_continuation_token = optional_text(top_level(), "NextContinuationToken")?;
        // Without a nonblank token a paging loop would refetch page one forever.
        // Blank tokens use the compatibility whitespace set, which includes U+001C through U+001F.
        if is_truncated
            && next_continuation_token
                .as_deref()
                .is_none_or(compat::is_blank)
        {
            return Err(refuse("truncated page carries no continuation token"));
        }
        Ok(Listing {
            contents,
            is_truncated,
            next_continuation_token,
        })
    }
}

fn require_xml_1_0(xml: &str) -> Result<(), ObjectStoreException> {
    // Check for XML 1.0 explicitly because roxmltree leaves the version unchecked and reads
    // `<?xml` followed by a tab or newline as a processing instruction. XML 1.1 treats U+0085
    // and U+2028 as line endings, which would change the decoded text.
    let Some(rest) = xml.strip_prefix("<?xml") else {
        return Ok(());
    };
    let space = [' ', '\t', '\r', '\n'];
    let version = rest
        .strip_prefix(space)
        .and_then(|rest| rest.trim_start_matches(space).strip_prefix("version"))
        .and_then(|rest| rest.trim_start_matches(space).strip_prefix('='))
        .map(|rest| rest.trim_start_matches(space));
    if version.is_some_and(|value| value.starts_with("\"1.0\"") || value.starts_with("'1.0'")) {
        Ok(())
    } else {
        Err(refuse("malformed XML declaration"))
    }
}

fn require_scalar_references(document: &Document<'_>) -> Result<(), ObjectStoreException> {
    // Refuse surrogate and out-of-range references because roxmltree would substitute U+FFFD
    // and change the key. Comments, CDATA and processing instructions keep references literal.
    let xml = document.input_text();
    let mut from = 0;
    while let Some(offset) = xml[from..].find(['<', '&']) {
        let at = from + offset;
        let rest = &xml[at..];
        let literal_end = if rest.starts_with("<!--") {
            Some("-->")
        } else if rest.starts_with("<![CDATA[") {
            Some("]]>")
        } else if rest.starts_with("<?") {
            Some("?>")
        } else {
            None
        };
        if let Some(end) = literal_end {
            // The parser refuses '<' in declaration values, so every '<' reached here, even after a
            // quoted `?>` ended the declaration skip early, opens markup the parser accepted, and each
            // accepted comment, CDATA section or instruction ends at its terminator's first occurrence.
            from = at + rest.find(end).expect("XML parser validated terminator") + end.len();
            continue;
        }
        if let Some(reference) = rest.strip_prefix("&#") {
            // The parser validates references in text and attributes. Declaration pseudo-attributes
            // are read raw, so a quoted `?>` there can expose an unvalidated `&#` to this scan.
            let malformed_declaration = || refuse("malformed XML declaration");
            let end = reference.find(';').ok_or_else(malformed_declaration)?;
            let digits = &reference[..end];
            let (digits, radix) = digits
                .strip_prefix('x')
                .map_or((digits, 10), |hex| (hex, 16));
            // XML numeric references use ASCII decimal or hex digits. Hex requires a lowercase x.
            let code_point =
                u32::from_str_radix(digits, radix).map_err(|_| malformed_declaration())?;
            if char::from_u32(code_point).is_none() {
                return Err(refuse("character reference is not a legal XML character"));
            }
        }
        from = at + 1;
    }
    Ok(())
}

fn require_named_prefixes(document: &Document<'_>) -> Result<(), ObjectStoreException> {
    // roxmltree reads an empty prefix as no prefix, so it accepts `<:Contents>` closed by
    // `</Contents>` and the source-name match would silently leave that block out of the listing.
    // Inspect only element sources because comments, CDATA and PIs may hold a raw `<:`.
    // The last `</` in an element source belongs to its own end tag, since attributes and
    // self-closing tags cannot contain `<`.
    let input = document.input_text();
    for element in document.descendants().filter(Node::is_element) {
        let source = &input[element.range()];
        let end_tag = source.rfind("</").map(|at| &source[at..]);
        if source.starts_with("<:") || end_tag.is_some_and(|tag| tag.starts_with("</:")) {
            return Err(refuse("element tag with an empty namespace prefix"));
        }
    }
    Ok(())
}

fn named(node: Node<'_, '_>, tag: &str) -> bool {
    // Match unprefixed names, including names in a default namespace.
    node.has_tag_name(tag)
        && node.document().input_text()[node.range()]
            .strip_prefix('<')
            .and_then(|source| source.strip_prefix(tag))
            .is_some_and(|rest| rest.starts_with(['>', '/', ' ', '\t', '\r', '\n']))
}

fn required_text<'a, 'input: 'a>(
    scope: impl Iterator<Item = Node<'a, 'input>>,
    tag: &str,
) -> Result<String, ObjectStoreException> {
    optional_text(scope, tag)?.ok_or_else(|| refuse(format!("missing <{tag}> element")))
}

fn optional_text<'a, 'input: 'a>(
    scope: impl Iterator<Item = Node<'a, 'input>>,
    tag: &str,
) -> Result<Option<String>, ObjectStoreException> {
    let mut matches = scope.filter(|node| named(*node, tag));
    let Some(node) = matches.next() else {
        return Ok(None);
    };
    if matches.next().is_some() {
        return Err(refuse(format!("duplicate <{tag}> element")));
    }
    // XML entity/reference decoding and line normalization apply once. Concatenating text nodes
    // also reads valid split text (comments, CDATA, child elements) the way DOM textContent does.
    Ok(Some(
        node.descendants()
            .filter(Node::is_text)
            .filter_map(|node| node.text())
            .collect(),
    ))
}

fn size_of(block: Node<'_, '_>) -> Option<i64> {
    // A provider quirk in this advisory field must not acquire boot-refusal authority. Missing,
    // duplicated, attributed, padded, signed or overflowing values all use conservative packing.
    // Descendant scope is deliberate: a single Owner/Size counts too, as in the DOM oracle.
    let mut sizes = block
        .descendants()
        .skip(1)
        .filter(|node| named(*node, "Size"));
    let node = sizes.next()?;
    if sizes.next().is_some() {
        return None;
    }
    // Parser offsets are internal UTF-8 byte boundaries, never wire offsets.
    // Retain the plain lexical form: decoded references or child text must not invent a size.
    let raw = &block.document().input_text()[node.range()];
    let digits = raw.strip_prefix("<Size>")?.strip_suffix("</Size>")?;
    // Require unsigned ASCII digits. An out-of-range i64 leaves the size unknown.
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    compat::to_long_or_null(digits)
}

fn cap(value: &str) -> String {
    // Bound hostile wire text to complete scalars within an 80 UTF-16-unit limit.
    if compat::utf16_len(value) <= 80 {
        return value.to_owned();
    }
    let mut units = 0;
    let capped: String = value
        .chars()
        .take_while(|character| {
            units += character.len_utf16();
            units <= 80
        })
        .collect();
    capped + "..."
}

fn refuse(reason: impl AsRef<str>) -> ObjectStoreException {
    ObjectStoreException::new(format!(
        "ListObjectsV2 response refused: {}",
        reason.as_ref()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const CASES: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/list-response/cases.tsv"
    ));

    fn unhex(value: &str) -> String {
        assert!(value.is_ascii());
        assert_eq!(value.len() % 2, 0);
        String::from_utf8(
            (0..value.len())
                .step_by(2)
                .map(|at| u8::from_str_radix(&value[at..at + 2], 16).unwrap())
                .collect(),
        )
        .unwrap()
    }

    fn rows() -> impl Iterator<Item = Vec<&'static str>> {
        compat::lines(CASES)
            .filter(|line| !line.is_empty() && !line.starts_with('#'))
            .map(|line| line.split('\t').collect())
    }

    fn assert_cases(group: &str, count: usize) {
        assert_eq!(rows().count(), 117);
        let mut seen = 0;
        for row in rows().filter(|row| row[0] == group) {
            seen += 1;
            assert_eq!(row.len(), 6);
            let xml = unhex(row[2]);
            let parsed = ListResponseParser::parse(&xml);
            if row[1] == "ERR" {
                let failure = parsed.expect_err(&xml);
                assert!(failure.message().contains(row[3]), "{xml:?}: {failure}");
                continue;
            }
            assert_eq!(row[1], "OK");
            let expected = Listing {
                contents: row[5]
                    .split(';')
                    .filter(|entry| !entry.is_empty())
                    .map(|entry| {
                        let fields: Vec<_> = entry.split(':').collect();
                        assert_eq!(fields.len(), 3);
                        Entry {
                            key: unhex(fields[0]),
                            etag: unhex(fields[1]),
                            size: (fields[2] != "-").then(|| fields[2].parse().unwrap()),
                        }
                    })
                    .collect(),
                is_truncated: row[3].parse().unwrap(),
                next_continuation_token: (row[4] != "-").then(|| unhex(row[4])),
            };
            assert_eq!(parsed.unwrap(), expected, "{xml:?}");
        }
        assert_eq!(seen, count, "{group}");
    }

    #[test]
    fn golden_a_one_page_listing_in_the_documented_s3_shape() {
        assert_cases("golden_one_page", 1);
    }

    #[test]
    fn golden_a_truncated_page_carries_its_continuation_token() {
        assert_cases("golden_truncated", 1);
    }

    #[test]
    fn an_empty_listing_has_no_contents_and_no_token() {
        assert_cases("empty", 1);
    }

    #[test]
    fn entities_and_numeric_character_references_decode_in_text_nodes() {
        assert_cases("entities", 1);
    }

    #[test]
    fn a_token_inside_a_contents_block_never_masquerades_as_pagination_state() {
        assert_cases("token_inside_contents", 1);
    }

    #[test]
    fn size_is_advisory_a_plain_integer_extracts_every_other_well_formed_shape_yields_null_never_a_refusal()
     {
        // A weird Size changes packing only; granting it refusal power would prevent boot for a
        // provider quirk that was harmless before declared sizes were read at all.
        assert_cases("advisory_size", 10);
    }

    #[test]
    fn a_leading_bom_in_decoded_xml_is_refused() {
        assert_cases("bom", 1);
    }

    #[test]
    fn numeric_character_references_are_strict_ascii_char_refs_malformed_forms_refuse_p1() {
        assert_cases("strict_charrefs", 9);
    }

    #[test]
    fn literal_cr_crlf_in_accepted_text_is_normalized_to_lf_matching_the_dom_parser_p3() {
        // A literal CR next to a reference is still a line end; only `&#xD;` decodes to CR.
        assert_cases("line_normalization", 4);
    }

    #[test]
    fn an_untrusted_value_in_a_refusal_message_is_truncated_to_a_sane_cap_m4() {
        assert_cases("capped_refusal", 1);
        let row = rows().find(|row| row[0] == "capped_refusal").unwrap();
        let failure = ListResponseParser::parse(&unhex(row[2])).unwrap_err();
        // Parser wording changes, but hostile wire text still cannot inflate diagnostics.
        let reason = failure
            .message()
            .strip_prefix("ListObjectsV2 response refused: ")
            .unwrap();
        assert!(compat::utf16_len(reason) <= 83);
        assert!(reason.ends_with("..."));
        assert!(!reason.contains(&"z".repeat(81)));
    }

    #[test]
    fn valid_xml_declaration_variants_single_quoted_with_standalone_are_accepted() {
        assert_cases("xml_declarations", 5);
    }

    #[test]
    fn an_xml_declaration_other_than_version_1_0_is_refused() {
        // XML 1.1 rules would decode different text (U+0085 ends a line there), so the body is
        // never read with 1.0 rules. The tab form is a processing instruction to roxmltree.
        assert_cases("xml_version", 4);
    }

    #[test]
    fn a_contents_block_with_a_dangling_sibling_tag_is_refused_not_read_as_a_bogus_entry() {
        // Reading only Key/ETag must not silently ignore malformed siblings.
        assert_cases("dangling_sibling", 1);
    }

    #[test]
    fn refusals_everything_outside_the_frozen_shape_throws_never_guesses() {
        // Valid XML forms now have separate acceptance cases; malformed documents and ambiguous
        // or missing load-bearing fields retain their refusal class.
        assert_cases("refusals", 19);
    }

    #[test]
    fn a_non_ascii_named_element_refuses_the_ascii_xml_name_restriction_edition_independent() {
        // 中 is a valid XML name. The XML NameStartChar production excludes ª.
        assert_cases("unicode_names", 2);
    }

    #[test]
    fn valid_xml_forms_are_accepted_by_the_real_parser() {
        assert_cases("valid_xml_deviations", 6);
    }

    #[test]
    fn advisory_size_retains_lexical_shape_descendant_scope_and_i64_boundaries() {
        assert_cases("size_boundaries", 11);
    }

    #[test]
    fn truncated_pages_require_a_nonblank_token_outside_contents() {
        assert_cases("pagination_refuses", 7);
        assert_cases("pagination_nonblank", 1);
    }

    #[test]
    fn ambiguous_fields_and_malformed_ignored_regions_refuse() {
        assert_cases("structural_boundaries", 14);
    }

    #[test]
    fn field_search_uses_descendants_and_excludes_prefixed_names() {
        assert_cases("descendant_scope", 2);
        assert_cases("qualified_names", 2);
    }

    #[test]
    fn an_empty_prefix_on_any_element_tag_refuses_rather_than_dropping_the_element() {
        // roxmltree reads `<:Contents>` as an unprefixed name, so a lenient read would omit an
        // object from the listing. Raw `<:` in comments, CDATA and PIs still accepts.
        assert_cases("empty_prefix", 5);
    }

    #[test]
    fn invalid_scalar_references_refuse_but_literal_regions_and_valid_scalars_survive() {
        assert_cases("invalid_scalar_references", 5);
        assert_cases("literal_reference_regions", 3);
    }

    #[test]
    fn unterminated_reference_after_a_false_declaration_terminator_is_refused() {
        let xml =
            r#"<?xml version="1.0" standalone="?>&#"?><a><IsTruncated>false</IsTruncated></a>"#;
        let failure = ListResponseParser::parse(xml).unwrap_err();
        assert_eq!(
            failure.message(),
            "ListObjectsV2 response refused: malformed XML declaration"
        );
    }

    #[test]
    fn invalid_reference_digits_after_a_false_declaration_terminator_are_refused() {
        let xml =
            r#"<?xml version="1.0" standalone="?>&#z;"?><a><IsTruncated>false</IsTruncated></a>"#;
        let failure = ListResponseParser::parse(xml).unwrap_err();
        assert_eq!(
            failure.message(),
            "ListObjectsV2 response refused: malformed XML declaration"
        );
    }

    #[test]
    fn markup_openers_after_a_false_declaration_terminator_are_refused_by_the_parser() {
        // The scalar scan resumes inside the value, where a comment or CDATA opener would have no
        // terminator ahead. The parser refuses the '<' itself, so the scan never runs.
        for opener in ["<!--", "<![CDATA[", "<?pi"] {
            let xml = format!(
                r#"<?xml version="1.0" standalone="?>{opener}"?><a><IsTruncated>false</IsTruncated></a>"#
            );
            let failure = ListResponseParser::parse(&xml).unwrap_err();
            assert_eq!(
                failure.message(),
                r#"ListObjectsV2 response refused: expected '"' not '<' at 1:35"#,
                "{xml}"
            );
        }
    }

    #[test]
    fn diagnostic_caps_count_utf16_units_without_splitting_scalars() {
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/list-response/caps.tsv"
        ));
        let mut count = 0;
        for row in compat::lines(corpus).filter(|line| !line.is_empty() && !line.starts_with('#')) {
            count += 1;
            let (input, expected) = row.split_once('\t').unwrap();
            assert_eq!(cap(&unhex(input)), unhex(expected));
        }
        assert_eq!(count, 4);
    }
}
