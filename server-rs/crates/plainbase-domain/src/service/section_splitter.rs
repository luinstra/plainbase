//! Port of `server/src/main/kotlin/com/plainbase/domain/service/SectionSplitter.kt`.

use std::collections::HashMap;

use crate::page::{Heading, IndexedPage};
use crate::search::{PageDocuments, SectionDocument};

/// Shapes one published [`IndexedPage`] into its search-document set. Pure domain code over snapshot data: the
/// renderer already did the only parse, and nothing here reads a file or touches Markdown.
///
/// - The FIRST document is always the page-level title/metadata document (`heading_id` `None`). Its body is the
///   text before the first heading, which is empty when the page opens with a heading.
/// - One document per heading section follows, in document order. Each carries the section's OWN heading text, never
///   the breadcrumb (see [`SectionDocument`]), and the display `heading_path` derived from heading levels: the
///   ancestor of a heading is the nearest preceding heading of a lower level, the same rule assembly uses.
/// - Frontmatter metadata (the scalar-or-list collapse of `tags` and `aliases`, a scalar `owner`, and `status`
///   defaulting to `active`) repeats on every document of the page, so any hit can be filtered and ranked without a
///   join.
/// - C0 control characters except `\t` and `\n` are stripped from every text field (`\r` goes with them). That is
///   the invariant that makes the sentinel-marker snippet conversion safe.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SectionSplitter;

impl SectionSplitter {
    /// A page without a `status` key is an active page.
    pub const DEFAULT_STATUS: &'static str = "active";

    pub fn split(&self, page: &IndexedPage) -> Result<PageDocuments, SplitError> {
        #[cfg(test)]
        call_log::record_split(page.id);
        // Only looked up, never iterated. A repeated id keeps the last heading, matching the JVM server.
        let heading_by_id: HashMap<&str, &Heading> = page
            .headings
            .iter()
            .map(|heading| (heading.id.as_str(), heading))
            .collect();
        // Only looked up, never iterated. Key by the whole heading so equal headings share one entry
        // and the later breadcrumb wins, matching the JVM server.
        let breadcrumbs = breadcrumbs_of(&page.headings);
        let title = indexable(&page.title);
        let tags: Vec<String> = page
            .frontmatter
            .strings("tags")
            .iter()
            .map(|tag| indexable(tag))
            .collect();
        let aliases: Vec<String> = page
            .frontmatter
            .strings("aliases")
            .iter()
            .map(|alias| indexable(alias))
            .collect();
        let owner = page.frontmatter.scalar("owner").map(indexable);
        let status = indexable(
            page.frontmatter
                .scalar("status")
                .unwrap_or(Self::DEFAULT_STATUS),
        );

        let document =
            |heading_id: Option<&str>, body: &str| -> Result<SectionDocument, SplitError> {
                let heading = heading_id
                    .map(|id| {
                        heading_by_id
                            .get(id)
                            .copied()
                            .ok_or_else(|| SplitError::MissingHeading { key: id.to_owned() })
                    })
                    .transpose()?;
                let heading_path = match heading {
                    Some(heading) => breadcrumbs.get(heading).cloned().ok_or_else(|| {
                        // Unreachable: `heading` came from `page.headings`, and `breadcrumbs_of` keys every one of them.
                        SplitError::MissingHeading {
                            key: heading.id.clone(),
                        }
                    })?,
                    None => Vec::new(),
                };
                Ok(SectionDocument {
                    page_id: page.id,
                    heading_id: heading_id.map(str::to_owned),
                    title: title.clone(),
                    heading: heading.map(|heading| indexable(&heading.text)),
                    heading_path,
                    body: indexable(body),
                    tags: tags.clone(),
                    owner: owner.clone(),
                    aliases: aliases.clone(),
                    path: page.path.clone(),
                    status: status.clone(),
                })
            };

        let preamble = page
            .sections
            .iter()
            .find(|section| section.heading_id.is_none())
            .map_or("", |section| section.text.as_str());
        let mut sections = vec![document(None, preamble)?];
        for section in &page.sections {
            if let Some(heading_id) = section.heading_id.as_deref() {
                sections.push(document(Some(heading_id), &section.text)?);
            }
        }
        Ok(PageDocuments {
            page_id: page.id,
            content_hash: page.content_hash.clone(),
            root: page.root.clone(),
            path: page.path.clone(),
            sections,
        })
    }
}

/// A page whose sections name a heading the page does not have.
// A missing heading uses the JVM map lookup's error text (standard library 2.4.20). Full search sync
// logs it as a publication-listener failure. Streamed rebuilds release the reindex flag before HTTP
// answers 500 or offline reindex exits 1. Single-page sync yields `WrittenButUnindexed`; startup
// reconciliation leaves the page dirty. Rendered pages cannot reach this error: the renderer records
// every heading it gives an id, and the section walk takes its ids from that same map.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SplitError {
    #[error("Key {key} is missing in the map.")]
    MissingHeading { key: String },
}

/// The display breadcrumb per heading: the texts of its ancestors root-first, then its own text last. An ancestor is
/// the nearest preceding heading of a strictly lower level.
fn breadcrumbs_of(headings: &[Heading]) -> HashMap<&Heading, Vec<String>> {
    let mut ancestors: Vec<&Heading> = Vec::new();
    let mut breadcrumbs = HashMap::new();
    for heading in headings {
        while ancestors
            .last()
            .is_some_and(|last| last.level >= heading.level)
        {
            ancestors.pop();
        }
        let mut crumb: Vec<String> = ancestors
            .iter()
            .map(|ancestor| indexable(&ancestor.text))
            .collect();
        crumb.push(indexable(&heading.text));
        breadcrumbs.insert(heading, crumb);
        ancestors.push(heading);
    }
    breadcrumbs
}

/// Indexed text never carries a C0 control character other than `\t` and `\n`.
// Every removed character is ASCII and one UTF-16 unit long, so filtering Rust characters cannot
// split a surrogate pair and matches the JVM server's unit-wise filter.
fn indexable(text: &str) -> String {
    text.chars()
        .filter(|&c| c >= ' ' || c == '\t' || c == '\n')
        .collect()
}

/// A per-thread record of engine and splitter calls, so tests can check one ordered sequence. Test threads are not
/// shared, so each test sees only its own calls. Split recording is off until a test turns it on with [`spy`], as
/// the Kotlin tests install a `spyk` only where they count splits.
#[cfg(test)]
pub(crate) mod call_log {
    use std::cell::{Cell, RefCell};

    use crate::page::PageId;

    thread_local! {
        static ENTRIES: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
        static SPY: Cell<bool> = const { Cell::new(false) };
    }

    /// Clears the log and turns split recording on for this thread.
    pub(crate) fn spy() {
        ENTRIES.with_borrow_mut(|entries| entries.clear());
        SPY.set(true);
    }

    /// Clears the log and turns split recording off for this thread.
    pub(crate) fn start() {
        ENTRIES.with_borrow_mut(|entries| entries.clear());
        SPY.set(false);
    }

    pub(crate) fn record(entry: impl Into<String>) {
        ENTRIES.with_borrow_mut(|entries| entries.push(entry.into()));
    }

    pub(super) fn record_split(page: PageId) {
        if SPY.get() {
            record(format!("split:{page}"));
        }
    }

    /// Returns the entries in call order and clears the log.
    pub(crate) fn take() -> Vec<String> {
        ENTRIES.with_borrow_mut(std::mem::take)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::ops::RangeInclusive;

    use indexmap::IndexMap;
    use proptest::collection::vec;
    use proptest::prelude::*;
    use proptest::sample::select;

    use super::*;
    use crate::content::TreePath;
    use crate::page::{Frontmatter, FrontmatterValue, PageId, Scalar, StringList};
    use crate::render::RenderedSection;
    use crate::root::RootName;

    const ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";

    fn page(
        headings: Vec<Heading>,
        sections: Vec<RenderedSection>,
        frontmatter: Frontmatter,
        title: &str,
    ) -> IndexedPage {
        IndexedPage {
            id: PageId::require(ID).expect("valid page id"),
            root: RootName::PRIMARY,
            path: TreePath::require("notes/page.md").expect("valid path"),
            slug: "page".to_owned(),
            url_path: Some(TreePath::require("notes/page").expect("valid path")),
            title: title.to_owned(),
            frontmatter,
            materialized: false,
            markdown: String::new(),
            content_hash: format!("sha256:{}", "0".repeat(64)),
            commit: None,
            html: String::new(),
            headings,
            links: Vec::new(),
            sections,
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

    fn section(heading_id: Option<&str>, text: &str) -> RenderedSection {
        RenderedSection {
            heading_id: heading_id.map(str::to_owned),
            text: text.to_owned(),
        }
    }

    fn frontmatter_of(entries: Vec<(&str, FrontmatterValue)>) -> Frontmatter {
        Frontmatter {
            values: entries
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect::<IndexMap<_, _>>(),
        }
    }

    fn scalar(value: &str) -> FrontmatterValue {
        FrontmatterValue::Scalar(Scalar {
            value: value.to_owned(),
        })
    }

    fn string_list(values: Vec<String>) -> FrontmatterValue {
        FrontmatterValue::StringList(StringList { values })
    }

    /// Strings of C0 controls, with `a`, `B` and U+1F680, drawn uniformly as the Kotest `Arb.of` alphabet.
    fn c0_heavy_string(len: RangeInclusive<usize>) -> impl Strategy<Value = String> {
        let alphabet: Vec<char> = (0x00u32..=0x1F)
            .filter_map(char::from_u32)
            .chain(['a', 'B', '\u{1F680}'])
            .collect();
        vec(select(alphabet), len).prop_map(|chars| chars.into_iter().collect())
    }

    fn az_string(len: RangeInclusive<usize>) -> impl Strategy<Value = String> {
        let alphabet: Vec<char> = ('a'..='z').collect();
        vec(select(alphabet), len).prop_map(|chars| chars.into_iter().collect())
    }

    /// The Kotest nested `merge` of the C0-heavy, `a` to `z` and any-codepoint strings: weights 1, 1 and 2.
    /// The third arm draws uniformly from U+0000 to U+10FFFF, as Kotest's `Arb.codepoints()` does. Surrogates cannot
    /// be drawn in Rust, because `char` excludes them, so the filter drops those draws (about 0.2% of them).
    fn spicy_string() -> impl Strategy<Value = String> {
        let any_codepoint = (0..=0x10FFFFu32).prop_filter_map("scalar value", char::from_u32);
        prop_oneof![
            1 => c0_heavy_string(0..=12),
            1 => az_string(0..=16),
            2 => vec(any_codepoint, 0..=10).prop_map(|chars| chars.into_iter().collect::<String>()),
        ]
    }

    fn is_banned(c: char) -> bool {
        c < ' ' && c != '\t' && c != '\n'
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(1000))]

        #[test]
        fn no_c0_except_t_n_survives_into_any_document_text_field(
            title in spicy_string(),
            body in spicy_string(),
            owner in spicy_string(),
            tags in vec(spicy_string(), 0..=3),
        ) {
            let headings = vec![heading("h1", 1, &title)];
            let sections = vec![section(None, &body), section(Some("h1"), &body)];
            let fm = frontmatter_of(vec![
                ("owner", scalar(&owner)),
                ("status", scalar(&owner)),
                ("tags", string_list(tags.clone())),
                ("aliases", string_list(tags)),
            ]);
            let documents = SectionSplitter
                .split(&page(headings, sections, fm, &title))
                .expect("every section names a heading the page has");
            for doc in &documents.sections {
                let fields = [
                    Some(doc.title.as_str()),
                    doc.heading.as_deref(),
                    Some(doc.body.as_str()),
                    doc.owner.as_deref(),
                    Some(doc.status.as_str()),
                ]
                .into_iter()
                .flatten()
                .chain(doc.heading_path.iter().map(String::as_str))
                .chain(doc.tags.iter().map(String::as_str))
                .chain(doc.aliases.iter().map(String::as_str));
                for field in fields {
                    prop_assert!(!field.chars().any(is_banned), "banned character in {:?}", field);
                }
            }
        }

        // Random heading outlines: ids unique by construction, levels free-ranging so the breadcrumb stack sees
        // every shape (deepening, flat runs, level jumps in both directions).
        #[test]
        fn heading_path_is_consistent_with_heading_levels_independent_oracle_and_ends_in_the_own_text(
            rows in vec((1i32..=6, az_string(1..=8)), 0..=20),
        ) {
            assert_heading_outline(rows)?;
        }
    }

    #[test]
    fn heading_path_handles_siblings_endpoint_jumps_and_a_leading_level_six_heading() {
        // Force equal-level siblings, both endpoint jumps, and a level-six start with no parent.
        // Repeated text must keep distinct heading IDs and bodies.
        let boundaries = [
            (6, "a"),
            (6, "a"),
            (1, "b"),
            (1, "b"),
            (6, "a"),
            (6, "a"),
            (1, "b"),
            (1, "b"),
        ];
        assert_heading_outline(boundaries.map(|(level, text)| (level, text.to_owned())))
            .unwrap_or_else(|error| panic!("heading outline {boundaries:?}: {error}"));
    }

    fn assert_heading_outline(
        rows: impl IntoIterator<Item = (i32, String)>,
    ) -> proptest::test_runner::TestCaseResult {
        let headings: Vec<Heading> = rows
            .into_iter()
            .enumerate()
            .map(|(i, (level, text))| heading(&format!("h{i}"), level, &text))
            .collect();
        let sections = headings
            .iter()
            .map(|h| section(Some(&h.id), &format!("body of {}", h.id)))
            .collect();
        let documents = SectionSplitter
            .split(&page(
                headings.clone(),
                sections,
                Frontmatter::empty(),
                "Title",
            ))
            .expect("every section names a heading the page has")
            .sections;

        // The page-level document always leads.
        prop_assert_eq!(&documents[0].heading_id, &None);
        prop_assert!(documents[0].heading_path.is_empty());
        let section_docs = &documents[1..];
        let ids: Vec<_> = section_docs
            .iter()
            .map(|d| d.heading_id.as_deref())
            .collect();
        let expected_ids: Vec<_> = headings.iter().map(|h| Some(h.id.as_str())).collect();
        prop_assert_eq!(ids, expected_ids);
        for (i, (doc, heading)) in section_docs.iter().zip(&headings).enumerate() {
            prop_assert_eq!(&doc.heading_path, &breadcrumb_oracle(&headings, i));
            // The searchable heading is the heading's own text, never the joined breadcrumb.
            prop_assert_eq!(doc.heading.as_deref(), Some(heading.text.as_str()));
            prop_assert_eq!(&doc.body, &format!("body of {}", heading.id));
        }
        Ok(())
    }

    /// The breadcrumb rule, written independently: the nearest preceding heading of a STRICTLY lower level, recursively.
    fn breadcrumb_oracle(headings: &[Heading], index: usize) -> Vec<String> {
        let mut crumb = VecDeque::from([headings[index].text.clone()]);
        let mut level = headings[index].level;
        for previous in headings[..index].iter().rev() {
            if previous.level < level {
                crumb.push_front(previous.text.clone());
                level = previous.level;
            }
        }
        crumb.into_iter().collect()
    }

    #[test]
    fn c0_stripping_pin_bans_removed_r_included_t_and_n_kept_everything_else_untouched() {
        let sections = vec![section(Some("h1"), "\u{0}a\tb\nc\rd\u{1F}e")];
        let documents = SectionSplitter
            .split(&page(
                vec![heading("h1", 1, "t")],
                sections,
                Frontmatter::empty(),
                "Title",
            ))
            .expect("split");
        assert_eq!(
            documents.sections.last().expect("one section").body,
            "a\tb\ncde"
        );
    }

    #[test]
    fn preamble_text_becomes_the_page_level_body_no_preamble_section_means_an_empty_one() {
        let headings = vec![heading("h0", 1, "t")];
        let with_preamble = SectionSplitter
            .split(&page(
                headings.clone(),
                vec![section(None, "intro"), section(Some("h0"), "")],
                Frontmatter::empty(),
                "Title",
            ))
            .expect("split");
        assert_eq!(
            with_preamble.sections.first().expect("page doc").body,
            "intro"
        );
        let without = SectionSplitter
            .split(&page(
                headings,
                vec![section(Some("h0"), "")],
                Frontmatter::empty(),
                "Title",
            ))
            .expect("split");
        assert_eq!(without.sections.first().expect("page doc").body, "");
    }

    #[test]
    fn c2_scalar_or_list_collapse_a_scalar_tags_aliases_value_reads_as_a_one_item_list() {
        let fm = frontmatter_of(vec![
            ("tags", scalar("solo")),
            ("aliases", string_list(vec!["a".to_owned(), "b".to_owned()])),
        ]);
        let documents = SectionSplitter
            .split(&page(Vec::new(), Vec::new(), fm, "Title"))
            .expect("split");
        let doc = match documents.sections.as_slice() {
            [only] => only,
            other => panic!("expected one document, got {}", other.len()),
        };
        assert_eq!(doc.tags, ["solo"]);
        assert_eq!(doc.aliases, ["a", "b"]);
    }

    #[test]
    fn status_defaults_to_active_an_explicit_scalar_wins() {
        let plain = SectionSplitter
            .split(&page(Vec::new(), Vec::new(), Frontmatter::empty(), "Title"))
            .expect("split");
        assert_eq!(plain.sections.len(), 1);
        assert_eq!(plain.sections[0].status, "active");
        let archived = SectionSplitter
            .split(&page(
                Vec::new(),
                Vec::new(),
                frontmatter_of(vec![("status", scalar("archived"))]),
                "Title",
            ))
            .expect("split");
        let [only] = archived.sections.as_slice() else {
            panic!("expected one document, got {}", archived.sections.len());
        };
        assert_eq!(only.status, "archived");
    }

    #[test]
    fn a_section_naming_a_missing_heading_is_a_split_error_not_a_panic() {
        let sections = vec![section(Some("nope"), "orphan")];
        let error = SectionSplitter
            .split(&page(Vec::new(), sections, Frontmatter::empty(), "Title"))
            .expect_err("the heading is missing");
        assert_eq!(error.to_string(), "Key nope is missing in the map.");
    }
}
