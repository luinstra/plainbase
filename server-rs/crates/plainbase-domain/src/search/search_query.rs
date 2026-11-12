//! Port of `server/src/main/kotlin/com/plainbase/domain/search/SearchQuery.kt`.

use indexmap::IndexSet;

use crate::page::PageId;
use crate::root::RootName;

/// One engine query: plain-text `text` (the engine adapter owns turning it into engine syntax safely, never
/// the caller), a `limit`/`offset` page window, and an optional `status_filter` restricting hits to documents
/// whose `status` is in the set. The filter is port-level only: the REST `status` parameter is deliberately
/// left out of the frozen API surface.
// hazard 14: `limit` and `offset` are Kotlin `Int`s stored as given; the type neither clamps nor rejects them.
// SearchService.kt:60-61 rejects out-of-range values before it builds a query, and the FTS5 adapter binds both
// unchanged (Fts5SearchProvider.kt:193-194).
// No Hash: `IndexSet` does not implement `Hash`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchQuery {
    pub text: String,
    pub limit: i32,
    pub offset: i32,
    // hazard 3: Kotlin `setOf` keeps insertion order and `Set` equality ignores it. `IndexSet` keeps the order
    // and its equality ignores it too.
    pub status_filter: Option<IndexSet<String>>,
    pub root_filter: Option<RootName>,
}

impl SearchQuery {
    /// The Kotlin constructor with `statusFilter` and `rootFilter` at their `null` defaults.
    pub fn new(text: String, limit: i32, offset: i32) -> Self {
        Self {
            text,
            limit,
            offset,
            status_filter: None,
            root_filter: None,
        }
    }
}

/// One engine answer: `total` matching section documents and the requested page window of `hits`, both read
/// from the same engine snapshot (a hits/total pair never mixes generations).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResults {
    pub total: i64,
    pub hits: Vec<SearchHit>,
}

/// The minimal engine hit: identity, snippet, highlights, score, nothing more. Display fields (title, url,
/// heading text/path, citation) are assembled from the published snapshot at response time, never stored
/// engine-side, which is why a lagging engine can embarrass ranking but never citations.
#[derive(Debug, Clone)]
pub struct SearchHit {
    pub page_id: PageId,
    /// The root the engine INDEXED this document under. It is part of the hit's IDENTITY, not a display field, and
    /// the one thing a page id cannot carry: since per-root identity (ADR-0012) the SAME id may be live under SEVERAL
    /// roots at once, so an id names a page only together with its root. Assembly compares this against the root the
    /// page has in the CURRENT snapshot and DROPS the hit if they differ, so one root's snippet can never be served
    /// under another root's name, url and availability check (ADR-0011 D5, ADR-0012).
    pub root: RootName,
    /// The matched section's PB-SLUG-1 anchor; `None` for a page-level hit.
    pub heading_id: Option<String>,
    /// Plain text: no HTML, no markup, no marker characters.
    pub snippet: String,
    /// Ascending, non-overlapping, never splitting a surrogate pair. May be empty.
    pub highlights: Vec<Highlight>,
    /// Finite; higher is more relevant; values are engine-scaled, never comparable across engines. The type does not
    /// enforce finiteness, as the Kotlin type does not; the engine adapter is responsible for it.
    // hazard 14: the score reaches the wire as a JSON number (SearchService.kt:137, SearchDtos.kt:33), and
    // kotlinx.serialization and serde_json print doubles differently, so the protocol unit owns its text.
    pub score: f64,
}

// hazard 14: Kotlin's data-class `equals` compares a `Double` property with `Double.compare`, so every NaN equals
// every NaN and `0.0` differs from `-0.0`. IEEE `==` does neither, so the score is compared with those rules here.
impl PartialEq for SearchHit {
    fn eq(&self, other: &Self) -> bool {
        self.page_id == other.page_id
            && self.root == other.root
            && self.heading_id == other.heading_id
            && self.snippet == other.snippet
            && self.highlights == other.highlights
            && same_double(self.score, other.score)
    }
}

impl Eq for SearchHit {}

/// `Double.compare(a, b) == 0`: any NaN equals any NaN, and otherwise the bit patterns must match.
fn same_double(a: f64, b: f64) -> bool {
    if a.is_nan() {
        b.is_nan()
    } else {
        a.to_bits() == b.to_bits()
    }
}

/// A highlight range: UTF-16 code-unit offsets into the snippet, half-open `[start, end)`.
// hazard 1: the offsets count UTF-16 code units, as Kotlin's `String` indexes do. They reach the wire (the REST
// highlight DTO copies them unchanged), so they stay in UTF-16 units and the engine adapter converts its byte
// positions before it builds a hit.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Highlight {
    pub start: i32,
    pub end: i32,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(score: f64) -> SearchHit {
        SearchHit {
            page_id: PageId::require("0197bbbb-0000-7000-8000-000000000001")
                .expect("valid page id"),
            root: RootName::PRIMARY,
            heading_id: None,
            snippet: String::new(),
            highlights: Vec::new(),
            score,
        }
    }

    #[test]
    fn score_equality_follows_kotlin_double_compare() {
        // Same NaN payload with the sign bit flipped: still NaN, and Kotlin's `Double.compare` calls it equal.
        let other_nan = f64::from_bits(f64::NAN.to_bits() ^ (1u64 << 63));
        assert_eq!(hit(f64::NAN), hit(other_nan));
        assert_eq!(hit(1.5), hit(1.5));
        assert_ne!(hit(0.0), hit(-0.0));
    }

    // Each pair differs in one field and the compiled Kotlin `SearchHit.equals` calls every one of them unequal.
    #[test]
    fn hit_equality_compares_every_field() {
        let base = || SearchHit {
            page_id: PageId::require("0197bbbb-0000-7000-8000-000000000001")
                .expect("valid page id"),
            root: RootName::PRIMARY,
            heading_id: Some("intro".to_owned()),
            snippet: "snippet".to_owned(),
            highlights: vec![Highlight { start: 0, end: 3 }],
            score: 1.5,
        };
        assert_eq!(base(), base());
        let differing = [
            SearchHit {
                page_id: PageId::require("0197bbbb-0000-7000-8000-000000000002")
                    .expect("valid page id"),
                ..base()
            },
            SearchHit {
                root: RootName::require("notes").expect("valid root name"),
                ..base()
            },
            SearchHit {
                heading_id: Some("setup".to_owned()),
                ..base()
            },
            SearchHit {
                heading_id: None,
                ..base()
            },
            SearchHit {
                snippet: "Snippet".to_owned(),
                ..base()
            },
            SearchHit {
                highlights: vec![Highlight { start: 0, end: 4 }],
                ..base()
            },
            SearchHit {
                highlights: Vec::new(),
                ..base()
            },
        ];
        for other in differing {
            assert_ne!(base(), other);
        }
    }

    #[test]
    fn search_query_keeps_int_edges_unclamped() {
        let query = SearchQuery::new("q".to_owned(), i32::MIN, -1);
        assert_eq!(query.limit, i32::MIN);
        assert_eq!(query.offset, -1);
        assert_eq!(query.status_filter, None);
        assert_eq!(query.root_filter, None);

        let query = SearchQuery::new(String::new(), i32::MAX, i32::MIN);
        assert_eq!(query.limit, i32::MAX);
        assert_eq!(query.offset, i32::MIN);

        let results = SearchResults {
            total: i64::MAX,
            hits: Vec::new(),
        };
        assert_eq!(results.total, i64::MAX);
    }
}
