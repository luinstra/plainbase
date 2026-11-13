//! Port of `server/src/main/kotlin/com/plainbase/domain/service/SearchService.kt`.

use std::fmt;
use std::sync::Arc;

use indexmap::IndexMap;

use super::index_builder::IndexBuilder;
use super::policy_service::ServiceError;
use crate::content::{ContentPathPolicy, TreePath, allows_root_file};
use crate::kt;
use crate::page::{Citation, Heading, IndexedPage, PageId, PageIndex};
use crate::root::{RootAvailability, RootName, RootedPageId, Snapshot};
use crate::search::{Highlight, SearchHit, SearchProvider, SearchQuery, SearchResults};

/// The read service behind PB-SEARCH-1: raw query parameters in, a complete snapshot-coherent search payload out. The
/// parameter grammar lives HERE in the domain (the route only maps [`Outcome::InvalidQuery`] to a 400
/// `invalid_query`); every violation message names the rule it breaks, and those messages are frozen by the
/// PB-SEARCH-1 error-envelope goldens.
///
/// Assembly: engines return minimal hits, and display fields are joined against the CURRENT published
/// [`PageIndex`] snapshot, never read back from engine-stored copies. A hit whose page left the snapshot in the race
/// window between engine query and assembly is DROPPED (never served stale). [`Outcome::Results`]'s `hits` may therefore
/// run shorter than `min(limit, total - offset)`, the documented narrow race. A hit whose heading left `page.headings`
/// degrades to a page-level hit (stale anchors are never emitted). The coherence prize: a search citation always verifies
/// against what `GET /pages/{id}` serves at that moment, because both read the same snapshot.
pub struct SearchService {
    provider: Arc<dyn SearchProvider>,
    index_builder: Arc<IndexBuilder>,
    /// The liveness filter's source (ADR-0011 D5). It lands HERE, at assembly, not in SQL: assembly already joins
    /// every display field against the published snapshot and has `page.root` in hand, so the filter is one predicate,
    /// it respects the never-read-display-fields-from-engine-copies rule, and it needs no search.db query change.
    ///
    /// The honest consequence: the ENGINE's `total` still counts hits from unavailable roots, so a page of results simply
    /// runs SHORT, the same documented shape as the narrow race a snapshot-departed page already produces.
    availability: Arc<RootAvailability>,
    policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
}

impl fmt::Debug for SearchService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SearchService").finish_non_exhaustive()
    }
}

/// The outcome of [`SearchService::search`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Results(SearchPayload),
    /// A parameter-grammar violation; the message names the violated rule (the route's 400 `invalid_query`).
    InvalidQuery(String),
    InvalidRoot(String),
}

/// The assembled search response, before DTO mapping (`total` from the engine snapshot, hits joined against the
/// published snapshot).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchPayload {
    pub query: String,
    pub engine: String,
    pub limit: i32,
    pub offset: i32,
    pub total: i64,
    pub hits: Vec<SearchHitPayload>,
}

/// One response hit: engine fields (`snippet`, `highlights`, `score`) plus snapshot fields (everything else, `root`
/// included, because display fields join against the published snapshot and never against engine-stored copies).
#[derive(Debug, Clone)]
pub struct SearchHitPayload {
    pub page_id: PageId,
    pub root: RootName,
    pub path: TreePath,
    pub url: Option<String>,
    pub title: String,
    pub heading_id: Option<String>,
    pub heading_text: Option<String>,
    pub heading_path: Vec<String>,
    pub snippet: String,
    pub highlights: Vec<Highlight>,
    // hazard 14: `score` reaches the wire as a JSON number, and Kotlin's double text differs from serde_json's, so the
    // protocol unit owns the text. The value is copied unchanged (SearchService.kt:137).
    pub score: f64,
    pub citation: Citation,
}

// hazard 14: Kotlin's data-class `equals` compares `score` with `Double.compare`, so every NaN equals every NaN and
// `0.0` differs from `-0.0`. IEEE `==` does neither, so the score is compared with those rules here.
impl PartialEq for SearchHitPayload {
    fn eq(&self, other: &Self) -> bool {
        self.page_id == other.page_id
            && self.root == other.root
            && self.path == other.path
            && self.url == other.url
            && self.title == other.title
            && self.heading_id == other.heading_id
            && self.heading_text == other.heading_text
            && self.heading_path == other.heading_path
            && self.snippet == other.snippet
            && self.highlights == other.highlights
            && same_score(self.score, other.score)
            && self.citation == other.citation
    }
}

impl Eq for SearchHitPayload {}

/// `Double.compare(a, b) == 0`: any NaN equals any NaN, and otherwise the bit patterns must match.
fn same_score(a: f64, b: f64) -> bool {
    if a.is_nan() {
        b.is_nan()
    } else {
        a.to_bits() == b.to_bits()
    }
}

impl SearchService {
    /// The only `engine` value emitted today; future identifiers are purely additive.
    pub const ENGINE: &'static str = "embedded";
    /// Frozen: `q` is at most 512 UTF-16 code units after trimming.
    pub const MAX_QUERY_UTF16_UNITS: usize = 512;

    pub const MIN_LIMIT: i32 = 1;
    pub const MAX_LIMIT: i32 = 100;
    pub const DEFAULT_LIMIT: i32 = 20;

    pub const MIN_OFFSET: i32 = 0;
    /// Frozen: the full 0 to 10000 offset range is honored on every enabled engine.
    pub const MAX_OFFSET: i32 = 10_000;
    pub const DEFAULT_OFFSET: i32 = 0;

    /// The Kotlin constructor with `availability` at its default, `RootAvailability(kotlin.time.Clock.System)`, a new
    /// holder on the system clock. The composition root passes the shared holder through [`Self::with_availability`].
    pub fn new(
        provider: Arc<dyn SearchProvider>,
        index_builder: Arc<IndexBuilder>,
        policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
    ) -> Self {
        Self::with_availability(
            provider,
            index_builder,
            Arc::new(RootAvailability::new(Arc::new(kt::SystemClock))),
            policies,
        )
    }

    pub fn with_availability(
        provider: Arc<dyn SearchProvider>,
        index_builder: Arc<IndexBuilder>,
        availability: Arc<RootAvailability>,
        policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
    ) -> Self {
        Self {
            provider,
            index_builder,
            availability,
            policies,
        }
    }

    /// Runs the frozen parameter grammar over the raw parameters, then queries the engine and assembles the hits.
    // hazard 11: Kotlin throws the provider's StoreError through here. GuardedReadFacade.kt:224 passes it on. The REST
    // catch-all (KtorServer.kt:605-614) answers 500, and the MCP search tool's catchingErrors (PlainbaseMcpServer.kt:87,
    // :341-356) answers the `internal` tool error.
    pub fn search(
        &self,
        q: Option<&str>,
        limit: Option<&str>,
        offset: Option<&str>,
        root: Option<RootName>,
    ) -> Result<Outcome, ServiceError> {
        match grammar(q, limit, offset) {
            Ok(request) => self.execute(request, root),
            Err(error) => Ok(Outcome::InvalidQuery(error.to_string())),
        }
    }

    fn execute(&self, request: Request, root: Option<RootName>) -> Result<Outcome, ServiceError> {
        let Request {
            query,
            limit,
            offset,
        } = request;
        let query = SearchQuery {
            text: query,
            limit,
            offset,
            status_filter: None,
            root_filter: root,
        };
        let results = self.provider.search(&query)?;
        let snapshot = self.index_builder.current();
        // ONE availability snapshot per request, threaded: the same discipline as the page snapshot beside it.
        // A hit whose root is not serving is DROPPED here: a vanished root's section is carried forward, so its pages are
        // still in `byRootedId` and would otherwise be served, stale, from a root that answers 503 everywhere else. A
        // DETACHED root needs no arm: it has no section, so its hits already drop at the `byRootedId` join.
        let available = self.availability.current();
        Ok(Outcome::Results(hydrate(
            query.text,
            limit,
            offset,
            results,
            &snapshot,
            &available,
            &self.policies,
        )))
    }
}

/// A query that passed the parameter grammar.
struct Request {
    query: String,
    limit: i32,
    offset: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
enum GrammarError {
    #[error("q is required and must be non-empty after trimming")]
    QueryRequired,
    #[error("q exceeds {} UTF-16 code units", SearchService::MAX_QUERY_UTF16_UNITS)]
    QueryTooLong,
    #[error(
        "limit must be an integer between {} and {}",
        SearchService::MIN_LIMIT,
        SearchService::MAX_LIMIT
    )]
    InvalidLimit,
    #[error(
        "offset must be an integer between {} and {}",
        SearchService::MIN_OFFSET,
        SearchService::MAX_OFFSET
    )]
    InvalidOffset,
}

/// Checks the query, its length, then `limit`, then `offset`; errors name the violated rule.
fn grammar(
    q: Option<&str>,
    limit: Option<&str>,
    offset: Option<&str>,
) -> Result<Request, GrammarError> {
    // hazard 5: Kotlin `trim()` strips U+001C to U+001F and keeps U+0085, the reverse of `str::trim`.
    let query = kt::trim(q.unwrap_or_default());
    let limit_value = bounded_int(
        limit,
        SearchService::MIN_LIMIT,
        SearchService::MAX_LIMIT,
        SearchService::DEFAULT_LIMIT,
    );
    let offset_value = bounded_int(
        offset,
        SearchService::MIN_OFFSET,
        SearchService::MAX_OFFSET,
        SearchService::DEFAULT_OFFSET,
    );
    if query.is_empty() {
        return Err(GrammarError::QueryRequired);
    }
    // hazard 1: Kotlin `length` counts UTF-16 code units. `kt::utf16_len` counts them the same way, so a supplementary
    // character costs two toward the 512.
    if kt::utf16_len(query) > SearchService::MAX_QUERY_UTF16_UNITS {
        return Err(GrammarError::QueryTooLong);
    }
    let Some(limit) = limit_value else {
        return Err(GrammarError::InvalidLimit);
    };
    let Some(offset) = offset_value else {
        return Err(GrammarError::InvalidOffset);
    };
    Ok(Request {
        query: query.to_owned(),
        limit,
        offset,
    })
}

/// The integer rule: an absent parameter takes `default`. Otherwise it must be a strict integer within `min..=max`, else `None`.
// hazard 8: Kotlin `toIntOrNull()` accepts one leading `+` or `-` and non-ASCII decimal digits. `kt::to_int_or_null`
// accepts the same set, which `str::parse` does not.
// hazard 14: an out-of-range value is refused, not wrapped, and the range check cannot overflow.
#[must_use = "an invalid integer must refuse the query"]
fn bounded_int(text: Option<&str>, min: i32, max: i32, default: i32) -> Option<i32> {
    match text {
        None => Some(default),
        Some(text) => kt::to_int_or_null(text).filter(|value| (min..=max).contains(value)),
    }
}

/// The assembly over one engine answer, against one snapshot and one availability state. The reads and their order
/// are Kotlin's. The function is separate from [`SearchService::search`] only so the assembly can be tested without an
/// index builder.
fn hydrate(
    query: String,
    limit: i32,
    offset: i32,
    results: SearchResults,
    snapshot: &PageIndex,
    available: &Snapshot,
    policies: &IndexMap<RootName, Arc<ContentPathPolicy>>,
) -> SearchPayload {
    let hits = results
        .hits
        .into_iter()
        .filter_map(|hit| {
            // pageAt keys on (root, id), not on the page id alone (see [`assemble`]'s root rule): the same id may be live
            // under several roots, so one root's hit must never be paired with another root's page.
            let page = snapshot.page_at(&RootedPageId {
                root: hit.root.clone(),
                id: hit.page_id,
            })?;
            (available.is_available(&page.root)
                && allows_root_file(policies, &page.root, &page.path))
            .then(|| assemble(hit, page))
        })
        .collect();
    SearchPayload {
        query,
        engine: SearchService::ENGINE.to_owned(),
        limit,
        offset,
        total: results.total,
        hits,
    }
}

/// Adjudicated race window (accepted by design, not an oversight): when a page's CONTENT changes under the SAME id, an
/// engine queried between the snapshot publish and the sync that follows it may return a snippet or highlights from the
/// OLD text while everything assembled here (title, url, citation `content_hash`) is CURRENT. That is the assembly
/// working as designed. Display text is engine quality and may lag ("a lagging engine can embarrass ranking but never
/// citations"). The citation still verifies against the concurrent `GET /pages/{id}`, and the publication listener's
/// search sync closes the window at the next sync. Engine visibility is always absent, old or new, never torn.
///
/// **The one lag that is NOT adjudicated is a CROSS-ROOT one, and the caller drops it before we get here.** Since
/// per-root identity (ADR-0012) the same id may be live under several roots at once. The snapshot publishes BEFORE the
/// search sync that follows it, so a query landing in that window can return a hit the engine still holds under root A
/// for an id root A no longer has. Joining on the id alone would then pair root A's snippet with root B's url, root B's
/// citation and root B's availability check. That would serve one root's content under another's name, and slip past the
/// stale-content filter entirely when A is the root that is unavailable. Same id, different root is a different page, so
/// the hit is dropped (the short-page race, again). It returns at the next sync, correctly attributed.
fn assemble(hit: SearchHit, page: &IndexedPage) -> SearchHitPayload {
    // A null breadcrumb means the heading left the snapshot since the engine indexed: degrade to a page-level hit. The
    // citation carries the DEGRADED heading id for the same reason.
    let breadcrumb = hit
        .heading_id
        .as_deref()
        .and_then(|heading_id| breadcrumb_for(page, heading_id));
    let heading_id = breadcrumb.as_ref().and(hit.heading_id.as_ref()).cloned();
    let heading_text = breadcrumb.as_ref().and_then(|trail| trail.last()).cloned();
    SearchHitPayload {
        page_id: page.id,
        root: page.root.clone(),
        path: page.path.clone(),
        url: page.url(),
        title: page.title.clone(),
        heading_id: heading_id.clone(),
        heading_text,
        heading_path: breadcrumb.unwrap_or_default(),
        snippet: hit.snippet,
        highlights: hit.highlights,
        score: hit.score,
        citation: Citation {
            root: page.root.clone(),
            page_id: page.id,
            heading_id,
            path: page.path.clone(),
            content_hash: page.content_hash.clone(),
            commit: page.commit.clone(),
        },
    }
}

/// The breadcrumb: heading TEXTS ancestors-first, the hit's own text last (ancestor = the nearest preceding heading of
/// a lower level), recomputed from the snapshot's ordered headings. `None` when `heading_id` is no longer on the page,
/// which is the degradation signal.
fn breadcrumb_for(page: &IndexedPage, heading_id: &str) -> Option<Vec<String>> {
    let mut trail: Vec<&Heading> = Vec::new();
    for heading in &page.headings {
        while trail.last().is_some_and(|last| last.level >= heading.level) {
            trail.pop();
        }
        trail.push(heading);
        if heading.id == heading_id {
            return Some(trail.iter().map(|entry| entry.text.clone()).collect());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::{Frontmatter, RootSection};
    use crate::root::{Unavailable, UnavailableCause};
    use indexmap::IndexSet;
    use time::OffsetDateTime;

    const ALPHA: &str = "0197bbbb-0000-7000-8000-000000000001";
    const VANISHED: &str = "0197dead-aaaa-7bbb-8ccc-000000000001";

    fn alpha_id() -> PageId {
        PageId::require(ALPHA).expect("valid page id")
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

    /// The page at `docs/alpha`, served at `/docs/alpha`.
    fn alpha_page(title: &str, headings: Vec<Heading>) -> IndexedPage {
        IndexedPage {
            id: alpha_id(),
            root: RootName::PRIMARY,
            path: TreePath::require("alpha.md").expect("valid path"),
            slug: "alpha".to_owned(),
            url_path: Some(TreePath::require("alpha").expect("valid url path")),
            title: title.to_owned(),
            frontmatter: Frontmatter::empty(),
            materialized: false,
            markdown: String::new(),
            content_hash: "sha256-alpha".to_owned(),
            commit: None,
            html: String::new(),
            headings,
            links: Vec::new(),
            sections: Vec::new(),
        }
    }

    fn index_of(pages: Vec<IndexedPage>) -> PageIndex {
        let section = RootSection {
            root: RootName::PRIMARY,
            pages: pages.into_iter().map(Arc::new).collect(),
            folders: Vec::new(),
            assets: IndexSet::new(),
        };
        PageIndex::new(vec![section]).expect("one section with unique ids and URL paths")
    }

    fn serving() -> Snapshot {
        Snapshot::new(IndexMap::new())
    }

    fn primary_unavailable() -> Snapshot {
        Snapshot::new(IndexMap::from([(
            RootName::PRIMARY,
            Unavailable {
                cause: UnavailableCause::Vanished,
                since: OffsetDateTime::UNIX_EPOCH,
            },
        )]))
    }

    fn policy(file_allowed: bool) -> IndexMap<RootName, Arc<ContentPathPolicy>> {
        IndexMap::from([(
            RootName::PRIMARY,
            Arc::new(ContentPathPolicy::create(
                move |_| file_allowed,
                |_| true,
                |_| true,
            )),
        )])
    }

    fn hit(page_id: &str, root: RootName, heading_id: Option<&str>, score: f64) -> SearchHit {
        SearchHit {
            page_id: PageId::require(page_id).expect("valid page id"),
            root,
            heading_id: heading_id.map(str::to_owned),
            snippet: "...body...".to_owned(),
            highlights: Vec::new(),
            score,
        }
    }

    fn engine(total: i64, hits: Vec<SearchHit>) -> SearchResults {
        SearchResults { total, hits }
    }

    fn assemble_over(
        snapshot: &PageIndex,
        available: &Snapshot,
        policies: &IndexMap<RootName, Arc<ContentPathPolicy>>,
        results: SearchResults,
    ) -> SearchPayload {
        hydrate(
            "shared".to_owned(),
            20,
            0,
            results,
            snapshot,
            available,
            policies,
        )
    }

    #[test]
    fn a_hit_whose_page_left_the_snapshot_is_dropped_and_the_total_stays_engine_truth() {
        let snapshot = index_of(vec![alpha_page(
            "Alpha",
            vec![heading("alpha", 1, "Alpha")],
        )]);
        let results = engine(
            2,
            vec![
                hit(ALPHA, RootName::PRIMARY, Some("alpha"), 2.0),
                hit(VANISHED, RootName::PRIMARY, None, 1.0),
            ],
        );

        let payload = assemble_over(&snapshot, &serving(), &policy(true), results);

        assert_eq!(payload.total, 2);
        assert_eq!(
            payload
                .hits
                .iter()
                .map(|found| found.page_id)
                .collect::<Vec<_>>(),
            vec![alpha_id()]
        );
        assert_eq!(payload.query, "shared");
        assert_eq!(payload.engine, "embedded");
        assert_eq!((payload.limit, payload.offset), (20, 0));
    }

    #[test]
    fn a_hit_on_a_root_that_is_not_serving_is_dropped_and_the_total_stays_engine_truth() {
        let snapshot = index_of(vec![alpha_page(
            "Alpha",
            vec![heading("alpha", 1, "Alpha")],
        )]);
        let results = engine(1, vec![hit(ALPHA, RootName::PRIMARY, Some("alpha"), 1.0)]);

        let payload = assemble_over(&snapshot, &primary_unavailable(), &policy(true), results);

        assert_eq!(payload.hits, Vec::new());
        assert_eq!(payload.total, 1);
    }

    #[test]
    fn a_hit_whose_path_the_root_policy_hides_is_dropped_during_hydration() {
        let snapshot = index_of(vec![alpha_page(
            "Alpha",
            vec![heading("alpha", 1, "Alpha")],
        )]);
        let results = engine(1, vec![hit(ALPHA, RootName::PRIMARY, Some("alpha"), 1.0)]);

        let payload = assemble_over(&snapshot, &serving(), &policy(false), results);

        assert_eq!(payload.hits, Vec::new());
        assert_eq!(payload.total, 1);
    }

    #[test]
    fn a_hit_the_engine_indexed_under_another_root_is_dropped() {
        let snapshot = index_of(vec![alpha_page(
            "Alpha",
            vec![heading("alpha", 1, "Alpha")],
        )]);
        let archive = RootName::require("archive").expect("valid root name");
        let results = engine(1, vec![hit(ALPHA, archive, Some("alpha"), 1.0)]);

        let payload = assemble_over(&snapshot, &serving(), &policy(true), results);

        assert_eq!(payload.hits, Vec::new());
        assert_eq!(payload.total, 1);
    }

    #[test]
    fn a_hit_whose_heading_left_the_snapshot_degrades_to_a_page_level_hit() {
        let snapshot = index_of(vec![alpha_page(
            "Alpha",
            vec![heading("alpha", 1, "Alpha"), heading("setup", 2, "Setup")],
        )]);
        let results = engine(
            1,
            vec![hit(ALPHA, RootName::PRIMARY, Some("renamed-away"), 1.0)],
        );

        let payload = assemble_over(&snapshot, &serving(), &policy(true), results);
        let degraded = payload.hits.first().expect("one hit survives");

        assert_eq!(degraded.heading_id, None);
        assert_eq!(degraded.heading_text, None);
        assert_eq!(degraded.heading_path, Vec::<String>::new());
        assert_eq!(degraded.url.as_deref(), Some("/docs/alpha"));
        assert_eq!(degraded.citation.heading_id, None);
        assert_eq!(degraded.citation.content_hash, "sha256-alpha");
    }

    #[test]
    fn display_fields_come_from_the_snapshot_and_the_breadcrumb_skips_sibling_levels() {
        let headings = vec![
            heading("alpha", 1, "Alpha"),
            heading("deep-dive", 3, "Deep Dive"),
            heading("setup", 2, "Setup"),
            heading("wiring", 3, "Wiring"),
        ];
        let snapshot = index_of(vec![alpha_page("Alpha Guide", headings)]);
        let results = engine(1, vec![hit(ALPHA, RootName::PRIMARY, Some("wiring"), 1.0)]);

        let payload = assemble_over(&snapshot, &serving(), &policy(true), results);
        let assembled = payload.hits.first().expect("one hit survives");

        assert_eq!(assembled.title, "Alpha Guide");
        assert_eq!(assembled.url.as_deref(), Some("/docs/alpha"));
        assert_eq!(assembled.heading_id.as_deref(), Some("wiring"));
        assert_eq!(assembled.heading_text.as_deref(), Some("Wiring"));
        assert_eq!(
            assembled.heading_path,
            vec!["Alpha".to_owned(), "Setup".to_owned(), "Wiring".to_owned()]
        );
        assert_eq!(assembled.citation.heading_id.as_deref(), Some("wiring"));
        assert_eq!(
            assembled.citation.uri(),
            format!("plainbase://docs/{ALPHA}#wiring@sha256-alpha")
        );
    }

    #[test]
    fn grammar_errors_keep_the_original_messages() {
        let too_long = "a".repeat(513);
        for (q, limit, offset, expected, message) in [
            (
                None,
                None,
                None,
                GrammarError::QueryRequired,
                "q is required and must be non-empty after trimming",
            ),
            (
                Some(too_long.as_str()),
                None,
                None,
                GrammarError::QueryTooLong,
                "q exceeds 512 UTF-16 code units",
            ),
            (
                Some("q"),
                Some("0"),
                None,
                GrammarError::InvalidLimit,
                "limit must be an integer between 1 and 100",
            ),
            (
                Some("q"),
                None,
                Some("-1"),
                GrammarError::InvalidOffset,
                "offset must be an integer between 0 and 10000",
            ),
        ] {
            let error = grammar(q, limit, offset).err().expect("invalid query");
            assert_eq!(error, expected);
            assert_eq!(error.to_string(), message);
        }
    }

    #[test]
    fn grammar_rejects_each_violation_with_the_kotlin_message_before_any_query() {
        let required = "q is required and must be non-empty after trimming";
        let too_long = "a".repeat(513);
        let message = |q: Option<&str>, limit: Option<&str>, offset: Option<&str>| {
            grammar(q, limit, offset)
                .err()
                .expect("an invalid request")
                .to_string()
        };

        assert_eq!(message(None, None, None), required);
        assert_eq!(message(Some("   "), None, None), required);
        assert_eq!(
            message(Some(too_long.as_str()), None, None),
            "q exceeds 512 UTF-16 code units"
        );
        for limit in ["0", "101", "x"] {
            assert_eq!(
                message(Some("ok"), Some(limit), None),
                "limit must be an integer between 1 and 100"
            );
        }
        for offset in ["-1", "10001"] {
            assert_eq!(
                message(Some("ok"), None, Some(offset)),
                "offset must be an integer between 0 and 10000"
            );
        }
        let accepted = grammar(Some("ok"), None, None).expect("defaults are valid");
        assert_eq!(
            (accepted.query.as_str(), accepted.limit, accepted.offset),
            ("ok", 20, 0)
        );
    }

    #[test]
    fn the_query_bound_counts_utf16_units_so_a_supplementary_character_costs_two() {
        let at_limit = "\u{1F600}".repeat(256);
        assert!(grammar(Some(at_limit.as_str()), None, None).is_ok());
        let over = "\u{1F600}".repeat(257);
        assert_eq!(
            grammar(Some(over.as_str()), None, None)
                .err()
                .map(|error| error.to_string())
                .as_deref(),
            Some("q exceeds 512 UTF-16 code units")
        );
    }

    #[test]
    fn q_is_trimmed_with_the_kotlin_whitespace_set() {
        let trimmed =
            grammar(Some("\u{001C} a \u{001F}"), None, None).expect("a visible query remains");
        assert_eq!(trimmed.query, "a");

        let blank = grammar(Some("\u{001C}\u{001F}"), None, None)
            .err()
            .map(|error| error.to_string());
        assert_eq!(
            blank.as_deref(),
            Some("q is required and must be non-empty after trimming")
        );

        let kept = grammar(Some("\u{0085}"), None, None).expect("U+0085 is not Kotlin whitespace");
        assert_eq!(kept.query, "\u{0085}");
    }

    #[test]
    fn int_parameters_follow_kotlin_to_int_or_null() {
        let limit_of = |text: &str| grammar(Some("q"), Some(text), None).map(|r| r.limit).ok();
        let offset_of = |text: &str| grammar(Some("q"), None, Some(text)).map(|r| r.offset).ok();

        assert_eq!(limit_of("+7"), Some(7));
        assert_eq!(limit_of("\u{0667}"), Some(7));
        assert_eq!(offset_of("-0"), Some(0));
        assert_eq!(offset_of("+0"), Some(0));
        for refused in [" 7", "7 ", "+", "1_0", "2147483648", "-2147483649"] {
            assert_eq!(limit_of(refused), None, "limit {refused:?}");
        }
        assert_eq!(offset_of("2147483648"), None);
    }

    #[test]
    fn a_payload_hit_compares_its_score_like_kotlin_double_compare() {
        let payload_hit = |score: f64| SearchHitPayload {
            page_id: alpha_id(),
            root: RootName::PRIMARY,
            path: TreePath::require("alpha.md").expect("valid path"),
            url: None,
            title: String::new(),
            heading_id: None,
            heading_text: None,
            heading_path: Vec::new(),
            snippet: String::new(),
            highlights: Vec::new(),
            score,
            citation: Citation {
                root: RootName::PRIMARY,
                page_id: alpha_id(),
                heading_id: None,
                path: TreePath::require("alpha.md").expect("valid path"),
                content_hash: String::new(),
                commit: None,
            },
        };
        let other_nan = f64::from_bits(f64::NAN.to_bits() ^ (1u64 << 63));
        assert_eq!(payload_hit(f64::NAN), payload_hit(other_nan));
        assert_ne!(payload_hit(0.0), payload_hit(-0.0));
        assert_eq!(payload_hit(1.5), payload_hit(1.5));
    }

    /// SearchServiceTest.kt:165 runs over a real IndexBuilder, so this module builds one from the crate's fakes.
    mod over_a_real_index_builder {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use super::*;
        use crate::content::ContentStore;
        use crate::history::{
            Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange, HistoryError,
            HistoryProvider,
        };
        use crate::page::{FrontmatterParser, PageIndexView};
        use crate::render::{MarkdownRenderer, RenderedPage};
        use crate::repository::{
            NoRetirements, NoTopology, PageCheckpointRepository, RetirementRepository, StoreError,
            UrlAlias, UrlAliasRepository,
        };
        use crate::root::{
            BindingLatch, HistoryMode, ObservationEpoch, Root, RootBackend, RootConvergence,
            RootLimbo, RootedPath,
        };
        use crate::search::{PageDocuments, PageSearchState, PageStreamError, RebuildError};
        use crate::service::absence_classifier::tests::{FakeContentStore, FakeRead, MemIdMap};
        use crate::service::{
            CitationFactory, FrontmatterPatcher, IndexBuilderPorts, IndexBuilderSource,
            PageIdentityService, UrlAliasRegistry, UuidV7IdProvider,
        };

        struct NoHistory;
        impl HistoryProvider for NoHistory {
            fn enabled(&self) -> bool {
                false
            }
            fn commit(
                &self,
                _: &TreePath,
                _: &[u8],
                _: Option<&CommitIdentity>,
                _: Option<&CommitIdentity>,
            ) -> Result<Option<Commit>, HistoryError> {
                unreachable!("history is off")
            }
            fn commit_changes(
                &self,
                _: &[HistoryChange],
                _: &str,
                _: &CommitIdentity,
                _: &CommitIdentity,
            ) -> Result<CommitOutcome, HistoryError> {
                unreachable!("history is off")
            }
            fn last_commits(
                &self,
                _: &[TreePath],
            ) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
                Ok(IndexMap::new())
            }
            fn log(&self, _: &TreePath, _: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
                Ok(Vec::new())
            }
            fn diff(&self, _: &str, _: &str, _: &TreePath) -> Result<FileDiff, HistoryError> {
                unreachable!("history is off")
            }
            fn prepare(&self) -> Result<(), HistoryError> {
                Ok(())
            }
            fn gate_check(&self) -> Result<(), HistoryError> {
                Ok(())
            }
            fn current_head(&self) -> Option<String> {
                None
            }
            fn is_ancestor(&self, _: &str, _: &str) -> bool {
                false
            }
            fn deleted_in(&self, _: &str, _: &str) -> Option<IndexSet<TreePath>> {
                None
            }
        }

        struct NoAliases;
        impl UrlAliasRepository for NoAliases {
            fn register(&self, _: &RootedPath, _: &RootedPageId) -> Result<(), StoreError> {
                Ok(())
            }
            fn find(&self, _: &RootedPath) -> Result<Option<RootedPageId>, StoreError> {
                Ok(None)
            }
            fn aliases(&self) -> Result<Vec<UrlAlias>, StoreError> {
                Ok(Vec::new())
            }
            fn drop_shadowed(&self, _: &RootedPath) -> Result<Option<UrlAlias>, StoreError> {
                Ok(None)
            }
        }

        struct NoCheckpoints;
        impl PageCheckpointRepository for NoCheckpoints {
            fn load(&self) -> IndexMap<RootedPageId, Option<TreePath>> {
                IndexMap::new()
            }
            fn replace(
                &self,
                _: &IndexMap<RootedPageId, Option<TreePath>>,
            ) -> Result<(), StoreError> {
                Ok(())
            }
        }

        struct NoFrontmatter;
        impl FrontmatterParser for NoFrontmatter {
            fn parse(&self, _: &[u8]) -> Frontmatter {
                Frontmatter::empty()
            }
        }

        struct Plain;
        impl MarkdownRenderer for Plain {
            fn render(&self, _: &TreePath, _: &[u8]) -> RenderedPage {
                RenderedPage {
                    html: String::new(),
                    headings: Vec::new(),
                    links: Vec::new(),
                    sections: Vec::new(),
                    blocks: Vec::new(),
                }
            }
            fn render_fragment(&self, _: &TreePath, markdown: &str) -> String {
                markdown.to_owned()
            }
        }

        fn plain<'v>(_: &'v dyn PageIndexView) -> Box<dyn MarkdownRenderer + 'v> {
            Box::new(Plain)
        }

        /// Kotlin's unstubbed `mockk<SearchProvider>()`: counts searches, and refuses every other call.
        #[derive(Default)]
        struct Counting(AtomicUsize);
        impl SearchProvider for Counting {
            fn index(&self, _: &[PageDocuments]) -> Result<(), StoreError> {
                unreachable!("the service only searches")
            }
            fn delete(&self, _: &[RootedPageId]) -> Result<(), StoreError> {
                unreachable!("the service only searches")
            }
            fn search(&self, _: &SearchQuery) -> Result<SearchResults, StoreError> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Ok(SearchResults {
                    total: 0,
                    hits: Vec::new(),
                })
            }
            fn rebuild(
                &self,
                _: &mut dyn Iterator<Item = Result<PageDocuments, PageStreamError>>,
                _: Option<IndexSet<RootedPageId>>,
            ) -> Result<(), RebuildError> {
                unreachable!("the service only searches")
            }
            fn indexed_state(&self) -> Result<IndexMap<RootedPageId, PageSearchState>, StoreError> {
                unreachable!("the service only searches")
            }
        }

        fn index_builder() -> Arc<IndexBuilder> {
            let store: Arc<dyn ContentStore> = Arc::new(
                FakeContentStore::new().with("alpha.md", FakeRead::Bytes(b"# Alpha\n".to_vec())),
            );
            let root = Root::new(
                RootName::PRIMARY,
                RootBackend::Local {
                    path: std::path::PathBuf::from("/roots/docs"),
                },
                true,
                HistoryMode::Off,
            );
            let retirements: Arc<dyn RetirementRepository> = Arc::new(NoRetirements);
            let ports = IndexBuilderPorts {
                frontmatter_parser: Arc::new(NoFrontmatter),
                renderer_factory: Arc::new(plain),
                identity: Arc::new(PageIdentityService::new(Arc::new(UuidV7IdProvider))),
                patcher: Arc::new(FrontmatterPatcher::default()),
                id_map: Arc::new(MemIdMap::default()),
                alias_registry: Arc::new(
                    UrlAliasRegistry::new(Arc::new(NoAliases)).expect("no aliases to load"),
                ),
                checkpoint: Arc::new(NoCheckpoints),
                citations: CitationFactory,
                registered_roots: std::collections::HashSet::from([RootName::PRIMARY]),
                listeners: Vec::new(),
                page_listeners: Vec::new(),
                search_indexer: None,
                availability: Arc::new(RootAvailability::new(Arc::new(kt::SystemClock))),
                retirements: retirements.clone(),
                limbo: Arc::new(RootLimbo::default()),
                epochs: Arc::new(ObservationEpoch::new(
                    retirements,
                    Arc::new(RootConvergence::new()),
                )),
                bindings: Arc::new(BindingLatch::new(Arc::new(NoTopology))),
                policies: policy(true),
            };
            let rank = |name: &RootName| if *name == RootName::PRIMARY { 0 } else { -1 };
            let sources = vec![IndexBuilderSource::new(root, store, Arc::new(NoHistory))];
            Arc::new(IndexBuilder::new(sources, &rank, ports).expect("one registered root"))
        }

        // Kotlin rebuilds first (`harness.builder.rebuild()`); `MemIdMap` models no bindings, so that rebuild fails
        // here. It is left out: validation never reads the snapshot, which is what this test pins. The last two
        // assertions are a control the Kotlin test does not have: one valid request reaches the provider once.
        #[test]
        fn a1_validation_rejects_before_any_engine_call_the_provider_is_never_queried_for_an_invalid_request()
         {
            let provider = Arc::new(Counting::default());
            let service = SearchService::new(provider.clone(), index_builder(), policy(true));
            let invalid = |q: Option<&str>, limit: Option<&str>, offset: Option<&str>| {
                matches!(
                    service.search(q, limit, offset, None),
                    Ok(Outcome::InvalidQuery(_))
                )
            };

            assert!(invalid(None, None, None));
            assert!(invalid(Some("   "), None, None));
            assert!(invalid(Some(&"a".repeat(513)), None, None));
            assert!(invalid(Some("ok"), Some("0"), None));
            assert!(invalid(Some("ok"), Some("101"), None));
            assert!(invalid(Some("ok"), Some("x"), None));
            assert!(invalid(Some("ok"), None, Some("-1")));
            assert!(invalid(Some("ok"), None, Some("10001")));
            assert_eq!(provider.0.load(Ordering::SeqCst), 0);

            assert!(matches!(
                service.search(Some("ok"), None, None, None),
                Ok(Outcome::Results(_))
            ));
            assert_eq!(provider.0.load(Ordering::SeqCst), 1);
        }

        #[test]
        fn execution_returns_the_trimmed_query_after_borrowing_it_for_search() {
            let service =
                SearchService::new(Arc::new(Counting::default()), index_builder(), policy(true));
            let Outcome::Results(payload) = service
                .search(Some("  find this  "), None, None, None)
                .unwrap()
            else {
                panic!("valid query must return results");
            };
            assert_eq!(payload.query, "find this");
        }

        #[test]
        fn the_limit_and_offset_bounds_are_inclusive() {
            let provider = Arc::new(Counting::default());
            let service = SearchService::new(provider.clone(), index_builder(), policy(true));
            for (limit, offset) in [("1", "0"), ("100", "10000")] {
                assert!(matches!(
                    service.search(Some("ok"), Some(limit), Some(offset), None),
                    Ok(Outcome::Results(_))
                ));
            }
            assert_eq!(provider.0.load(Ordering::SeqCst), 2);
        }
    }
}
