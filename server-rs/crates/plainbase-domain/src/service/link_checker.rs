//! Port of `server/src/main/kotlin/com/plainbase/domain/service/LinkChecker.kt`.

use std::collections::{HashMap, HashSet};

use crate::content::{PercentCoding, TreePath};
use crate::model::{BrokenReason, LinkOutcome, PageLink};
use crate::page::{IndexedPage, PageIndex};
use crate::root::{RootedPageId, RootedPath};

/// Whole-tree link and fragment validation over a published [`PageIndex`]: the engine behind the link acceptance gate,
/// and the one the `validate_links` MCP tool and REST route expose.
///
/// The checker AGGREGATES, it never re-resolves: every page's [`PageLink`] outcomes were produced by the single
/// render-time `LinkResolver` pass, so one resolution model exists in the tree. What the checker ADDS is the cross-page
/// concern resolution cannot decide alone: fragment (anchor) existence against the target page's heading ids, reported
/// as `broken_anchor`, the error class deliberately reserved for the link checker (see [`BrokenReason`]).
///
/// Pure domain code.
#[derive(Debug, Clone, Copy, Default)]
pub struct LinkChecker;

impl LinkChecker {
    /// Walks every page of `index` and reports each broken link or anchor, in page-then-document order.
    ///
    /// # Panics
    ///
    /// When a page outcome names a page outside `index`, which the snapshot's coherence rules out.
    // hazard 11: Kotlin throws IllegalArgumentException from `requireNotNull` (LinkChecker.kt:70) out of `check`. Its only
    // main caller is the request path (GuardedReadFacade.kt:119): REST has no handler for the type, so the StatusPages
    // catch-all contains it as a 500 `internal_error` (KtorServer.kt:605-614), and the MCP tool wrapper contains it as an
    // `internal` tool error (PlainbaseMcpServer.kt:346-356). This panics instead, so both the REST handler and the MCP
    // tool layer must catch the unwind to give those same answers.
    pub fn check(&self, index: &PageIndex) -> LinkReport {
        LinkReport {
            broken: Sweep::new(index).broken(),
        }
    }
}

/// One sweep over one snapshot; memoizes each target page's emitted anchor set across links.
struct Sweep<'a> {
    index: &'a PageIndex,
    // hazard 3: Kotlin's HashMap (LinkChecker.kt:32) is a private memo that is only looked up, so its order is never
    // observed. Keyed by the page's rooted identity: two roots may hold the same page id, and a bare-id key would let
    // one root's headings validate the other's anchors.
    anchors_by_page: HashMap<RootedPageId, HashSet<String>>,
}

impl<'a> Sweep<'a> {
    fn new(index: &'a PageIndex) -> Self {
        Sweep {
            index,
            anchors_by_page: HashMap::new(),
        }
    }

    fn broken(mut self) -> Vec<BrokenLink> {
        let index = self.index;
        index
            .pages()
            .iter()
            .flat_map(|page| page.links.iter().map(move |link| (page, link)))
            .filter_map(|(page, link)| self.broken_or_none(page, link))
            .collect()
    }

    fn broken_or_none(&mut self, page: &IndexedPage, link: &PageLink) -> Option<BrokenLink> {
        let reason = match &link.outcome {
            LinkOutcome::Broken { reason } => {
                Some(BrokenLinkReason::Unresolved { reason: *reason })
            }
            // Cross-page fragment: validated against the TARGET page's heading ids. The target is looked up before the
            // fragment is read, as Kotlin evaluates the arguments, so a page outside the snapshot panics even when the
            // link has no fragment.
            LinkOutcome::Page { page: target, url } => {
                let target = self.target_of(page, target);
                self.broken_anchor_or_none(url, target)
            }
            // Same-page anchor (`#...`): validated against THIS page's heading ids.
            LinkOutcome::Anchor { url } => self.broken_anchor_or_none(url, page),
            // Asset fragments (e.g. SVG views) and external URLs are outside the index's knowledge.
            LinkOutcome::Asset { .. } | LinkOutcome::External { .. } => None,
        };
        reason.map(|reason| BrokenLink {
            page: RootedPath {
                root: page.root.clone(),
                path: page.path.clone(),
            },
            target: link.target.clone(),
            text: link.text.clone(),
            reason,
        })
    }

    fn broken_anchor_or_none(
        &mut self,
        url: &str,
        target: &IndexedPage,
    ) -> Option<BrokenLinkReason> {
        // hazard 1: Kotlin `substringAfter('#', "")`: everything after the FIRST `#`. `#` is ASCII, so the byte split
        // is the UTF-16 split, and the index never leaves this function.
        let fragment = url.split_once('#').map_or("", |(_, fragment)| fragment);
        // No fragment to validate, including the conventional bare `#` (page top).
        if fragment.is_empty() {
            return None;
        }
        if self.anchors_of(target).contains(fragment) {
            None
        } else {
            Some(BrokenLinkReason::UnknownAnchor)
        }
    }

    /// The page's anchor set in the resolver's EMITTED form: a resolved URL carries its fragment strict-decoded and
    /// re-encoded by the single percent-coder, so heading ids are compared after the same
    /// [`PercentCoding::encode_segment`], with no decode round-trip here.
    // hazard 3: Kotlin's `toSet()` (LinkChecker.kt:63) is only probed with `in`, so a HashSet loses nothing.
    fn anchors_of(&mut self, page: &IndexedPage) -> &HashSet<String> {
        self.anchors_by_page
            .entry(page.rooted())
            .or_insert_with(|| {
                page.headings
                    .iter()
                    .map(|heading| PercentCoding::encode_segment(&heading.id))
                    .collect()
            })
    }

    /// A snapshot outcome can only reference a page of the SAME snapshot ([`PageIndex`] coherence). A render-time
    /// resolution is within-root, so the SOURCE page's root qualifies the target.
    fn target_of(&self, source: &IndexedPage, path: &TreePath) -> &'a IndexedPage {
        let key = RootedPath {
            root: source.root.clone(),
            path: path.clone(),
        };
        match self.index.by_path().get(&key) {
            Some(target) => target,
            None => panic!(
                "link outcome references a page outside the snapshot: {}",
                path.value()
            ),
        }
    }
}

/// The aggregated whole-tree result: an empty `broken` list means every link and anchor resolves.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LinkReport {
    pub broken: Vec<BrokenLink>,
}

impl LinkReport {
    pub fn clean(&self) -> bool {
        self.broken.is_empty()
    }
}

/// One broken link: the rooted page it appears on, the raw target as written, the link text, and the error class.
/// `page` is a [`RootedPath`] so reports from identical relative paths in two roots never merge (the wire DTO keeps
/// emitting the bare path string, so no wire shape changes).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BrokenLink {
    pub page: RootedPath,
    pub target: String,
    pub text: String,
    pub reason: BrokenLinkReason,
}

/// The checker-level error class: every render-time [`BrokenReason`] passes through verbatim
/// ([`BrokenLinkReason::Unresolved`], the frozen, append-only classes), plus the one class only the checker can decide:
/// [`BrokenLinkReason::UnknownAnchor`], `broken_anchor` on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BrokenLinkReason {
    Unresolved { reason: BrokenReason },
    UnknownAnchor,
}

impl BrokenLinkReason {
    /// The frozen wire string of the class.
    pub fn wire_value(self) -> &'static str {
        match self {
            Self::Unresolved { reason } => reason.wire_value(),
            Self::UnknownAnchor => "broken_anchor",
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use indexmap::IndexSet;

    use super::*;
    use crate::page::{Frontmatter, Heading, PageId, RootSection};
    use crate::render::RenderedSection;
    use crate::root::RootName;

    const X: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
    const Y: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5b";

    fn path(raw: &str) -> TreePath {
        TreePath::require(raw).unwrap()
    }

    fn rooted_path(root: &RootName, raw: &str) -> RootedPath {
        RootedPath {
            root: root.clone(),
            path: path(raw),
        }
    }

    fn heading(id: &str) -> Heading {
        Heading {
            id: id.to_owned(),
            level: 2,
            text: id.to_owned(),
            byte_start: None,
            byte_end: None,
        }
    }

    fn link(target: &str, text: &str, outcome: LinkOutcome) -> PageLink {
        PageLink {
            target: target.to_owned(),
            text: text.to_owned(),
            outcome,
        }
    }

    fn indexed(
        id: &str,
        root: &RootName,
        raw: &str,
        headings: &[&str],
        links: Vec<PageLink>,
    ) -> Arc<IndexedPage> {
        Arc::new(IndexedPage {
            id: PageId::require(id).unwrap(),
            root: root.clone(),
            path: path(raw),
            slug: "p".to_owned(),
            url_path: Some(path(raw.strip_suffix(".md").unwrap_or(raw))),
            title: "T".to_owned(),
            frontmatter: Frontmatter::empty(),
            materialized: false,
            markdown: String::new(),
            content_hash: "h".to_owned(),
            commit: None,
            html: String::new(),
            headings: headings.iter().map(|id| heading(id)).collect(),
            links,
            sections: vec![RenderedSection {
                heading_id: None,
                text: "body".to_owned(),
            }],
        })
    }

    fn section(root: &RootName, pages: Vec<Arc<IndexedPage>>) -> RootSection {
        RootSection {
            root: root.clone(),
            pages,
            folders: Vec::new(),
            assets: IndexSet::new(),
        }
    }

    // ---- LinkCheckerRootedAnchorTest ----

    /// The test's `page`: page id X, one heading per id, and one same-page link to `#anchor`.
    fn page(root: &RootName, raw: &str, heading_ids: &[&str], anchor: &str) -> Arc<IndexedPage> {
        let target = format!("#{anchor}");
        let anchor_link = link(
            &target,
            "see",
            LinkOutcome::Anchor {
                url: target.clone(),
            },
        );
        indexed(X, root, raw, heading_ids, vec![anchor_link])
    }

    #[test]
    fn a_same_page_anchor_is_validated_per_root_the_same_id_in_another_root_never_shadows_a_broken_anchor()
     {
        let extra = RootName::require("extra").unwrap();
        // main:X HAS the heading its anchor names; extra:X (SAME id) does NOT, so only extra's anchor is broken.
        let index = PageIndex::new(vec![
            section(
                &RootName::PRIMARY,
                vec![page(&RootName::PRIMARY, "a.md", &["target"], "target")],
            ),
            section(&extra, vec![page(&extra, "b.md", &[], "target")]),
        ])
        .unwrap();

        let broken = LinkChecker.check(&index).broken;
        let pages: Vec<RootedPath> = broken.into_iter().map(|it| it.page).collect();
        assert_eq!(pages, [rooted_path(&extra, "b.md")]);
    }

    #[test]
    fn both_roots_resolve_their_own_anchor_nothing_broken_the_control() {
        let extra = RootName::require("extra").unwrap();
        let index = PageIndex::new(vec![
            section(
                &RootName::PRIMARY,
                vec![page(&RootName::PRIMARY, "a.md", &["target"], "target")],
            ),
            section(&extra, vec![page(&extra, "b.md", &["target"], "target")]),
        ])
        .unwrap();

        assert!(LinkChecker.check(&index).broken.is_empty());
    }

    // ---- Behavior read from LinkChecker.kt ----

    /// The `LinkChecker` half of IndexBuilderMultiRootTest "link reports are rooted: identical relative paths in two
    /// roots never merge their failures": the snapshot that test's two `guides/g.md` pages render to.
    #[test]
    fn identical_relative_paths_in_two_roots_report_only_the_root_whose_anchor_is_broken() {
        let docs = RootName::PRIMARY;
        let extra = RootName::require("extra").unwrap();
        let nope = link(
            "#nope",
            "broken",
            LinkOutcome::Anchor {
                url: "#nope".to_owned(),
            },
        );
        let index = PageIndex::new(vec![
            section(
                &docs,
                vec![indexed(X, &docs, "guides/g.md", &["g"], vec![nope])],
            ),
            section(
                &extra,
                vec![indexed(Y, &extra, "guides/g.md", &["g"], Vec::new())],
            ),
        ])
        .unwrap();

        let broken = LinkChecker.check(&index).broken;
        assert_eq!(broken.len(), 1);
        assert_eq!(broken[0].page, rooted_path(&docs, "guides/g.md"));
        assert!(
            !broken
                .iter()
                .any(|it| it.page == rooted_path(&extra, "guides/g.md"))
        );
    }

    #[test]
    fn the_report_keeps_page_then_document_order_and_the_frozen_wire_values() {
        let docs = RootName::PRIMARY;
        let extra = RootName::require("extra").unwrap();
        let target_page = |page: &str, url: &str| LinkOutcome::Page {
            page: path(page),
            url: url.to_owned(),
        };
        let first = indexed(
            X,
            &docs,
            "a.md",
            &["intro", "caf\u{00E9} au lait", "a/b"],
            vec![
                link(
                    "b.md#missing",
                    "to b",
                    target_page("b.md", "/docs/b#missing"),
                ),
                link(
                    "nope.md",
                    "gone",
                    LinkOutcome::Broken {
                        reason: BrokenReason::Missing,
                    },
                ),
                link(
                    "#caf%C3%A9%20au%20lait",
                    "cafe",
                    LinkOutcome::Anchor {
                        url: "#caf%C3%A9%20au%20lait".to_owned(),
                    },
                ),
                link(
                    "#a%2Fb",
                    "slash",
                    LinkOutcome::Anchor {
                        url: "#a%2Fb".to_owned(),
                    },
                ),
                link(
                    "#",
                    "top",
                    LinkOutcome::Anchor {
                        url: "#".to_owned(),
                    },
                ),
                link("b.md", "plain", target_page("b.md", "/docs/b")),
                link("b.md#x#y", "two hashes", target_page("b.md", "/docs/b#x#y")),
                link(
                    "img.svg#view",
                    "svg",
                    LinkOutcome::Asset {
                        asset: path("img.svg"),
                        url: "/assets/docs/img.svg#view".to_owned(),
                    },
                ),
                link(
                    "https://e.com/#frag",
                    "ext",
                    LinkOutcome::External {
                        url: "https://e.com/#frag".to_owned(),
                    },
                ),
                link(
                    "javascript:x",
                    "js",
                    LinkOutcome::Broken {
                        reason: BrokenReason::BlockedScheme,
                    },
                ),
            ],
        );
        let second = indexed(
            Y,
            &docs,
            "b.md",
            &["x#y", "Intro"],
            vec![
                link("a.md#intro", "back", target_page("a.md", "/docs/a#intro")),
                link("a.md#INTRO", "case", target_page("a.md", "/docs/a#INTRO")),
                link(
                    "A.md",
                    "case path",
                    LinkOutcome::Broken {
                        reason: BrokenReason::CaseMismatch,
                    },
                ),
            ],
        );
        let elsewhere = indexed(
            X,
            &extra,
            "a.md",
            &[],
            vec![link(
                "#intro",
                "same id, other root",
                LinkOutcome::Anchor {
                    url: "#intro".to_owned(),
                },
            )],
        );
        let index = PageIndex::new(vec![
            section(&docs, vec![first, second]),
            section(&extra, vec![elsewhere]),
        ])
        .unwrap();

        let report = LinkChecker.check(&index);
        let rows: Vec<(String, &str, &str, &str)> = report
            .broken
            .iter()
            .map(|it| {
                (
                    format!("{}:{}", it.page.root, it.page.path),
                    it.target.as_str(),
                    it.text.as_str(),
                    it.reason.wire_value(),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                (
                    "docs:a.md".to_owned(),
                    "b.md#missing",
                    "to b",
                    "broken_anchor"
                ),
                ("docs:a.md".to_owned(), "nope.md", "gone", "broken_missing"),
                // `b.md`'s heading `x#y` is emitted as `x%23y`, and the fragment after the first `#` is `x#y`.
                (
                    "docs:a.md".to_owned(),
                    "b.md#x#y",
                    "two hashes",
                    "broken_anchor"
                ),
                (
                    "docs:a.md".to_owned(),
                    "javascript:x",
                    "js",
                    "blocked_scheme"
                ),
                (
                    "docs:b.md".to_owned(),
                    "a.md#INTRO",
                    "case",
                    "broken_anchor"
                ),
                (
                    "docs:b.md".to_owned(),
                    "A.md",
                    "case path",
                    "broken_case_mismatch"
                ),
                (
                    "extra:a.md".to_owned(),
                    "#intro",
                    "same id, other root",
                    "broken_anchor"
                ),
            ]
        );
        assert!(!report.clean());
        assert!(LinkReport { broken: Vec::new() }.clean());
    }

    #[test]
    fn every_broken_reason_passes_through_with_its_wire_value() {
        let reasons = [
            BrokenReason::Missing,
            BrokenReason::CaseMismatch,
            BrokenReason::Malformed,
            BrokenReason::OutsideContentRoot,
            BrokenReason::Ambiguous,
            BrokenReason::BlockedScheme,
        ];
        let wire: Vec<&str> = reasons
            .into_iter()
            .map(|reason| BrokenLinkReason::Unresolved { reason }.wire_value())
            .collect();
        assert_eq!(
            wire,
            [
                "broken_missing",
                "broken_case_mismatch",
                "broken_malformed",
                "outside_content_root",
                "ambiguous",
                "blocked_scheme",
            ]
        );
        assert_eq!(
            BrokenLinkReason::UnknownAnchor.wire_value(),
            "broken_anchor"
        );
    }

    #[test]
    #[should_panic(expected = "link outcome references a page outside the snapshot: ghost.md")]
    fn a_page_outcome_outside_the_snapshot_panics_even_without_a_fragment() {
        let docs = RootName::PRIMARY;
        let ghost = link(
            "ghost.md",
            "ghost",
            LinkOutcome::Page {
                page: path("ghost.md"),
                url: "/docs/ghost".to_owned(),
            },
        );
        let index = PageIndex::new(vec![section(
            &docs,
            vec![indexed(X, &docs, "a.md", &[], vec![ghost])],
        )])
        .unwrap();
        LinkChecker.check(&index);
    }

    #[test]
    #[should_panic(expected = "link outcome references a page outside the snapshot: b.md")]
    fn a_page_outcome_resolves_within_the_source_pages_root() {
        let docs = RootName::PRIMARY;
        let extra = RootName::require("extra").unwrap();
        // `b.md` exists only under `extra`, with the heading the fragment names.
        let cross = link(
            "b.md#top",
            "b",
            LinkOutcome::Page {
                page: path("b.md"),
                url: "/docs/b#top".to_owned(),
            },
        );
        let index = PageIndex::new(vec![
            section(&docs, vec![indexed(X, &docs, "a.md", &[], vec![cross])]),
            section(
                &extra,
                vec![indexed(Y, &extra, "b.md", &["top"], Vec::new())],
            ),
        ])
        .unwrap();
        LinkChecker.check(&index);
    }
}
