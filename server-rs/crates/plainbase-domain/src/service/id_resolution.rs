//! Port of `server/src/main/kotlin/com/plainbase/domain/service/IdResolution.kt`.

use std::fmt;

use crate::page::PageId;
use crate::root::RootName;

/// The outcome of resolving a bare [`PageId`] to the root that OWNS it (the id_map-first resolver, `PageRootResolver`).
/// Exactly one registered live claimant with no tombstone is [`IdResolution::One`]; two or more live claimants, OR one
/// live claimant ALONGSIDE a registered tombstone (the fail-closed MIXED case), is [`IdResolution::Ambiguous`]; no
/// registered live claimant (an unknown id, a binding under a detached root, OR a purely-retired id) is
/// [`IdResolution::None`]. A purely-retired id is NEVER `Ambiguous`: the surfaces split its 404/410/300 answer off the
/// tombstone list.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum IdResolution {
    /// Exactly one registered root holds the id LIVE, and no registered root holds a tombstone for it.
    One { root: RootName },

    /// The bare id refuses to resolve: 2+ registered roots hold it live, OR a live root holds it alongside a
    /// registered tombstone. `candidates` is the ranked registered-root union. `has_retired_candidate` is a DOMAIN
    /// flag only (never a serialized key): true when a candidate root holds a TOMBSTONE, so the mixed message can warn
    /// that some candidates have retired the id.
    ///
    /// Kotlin defaults `hasRetiredCandidate` to `false`. Callers here pass it explicitly.
    Ambiguous {
        candidates: Vec<RootName>,
        has_retired_candidate: bool,
    },

    /// No registered root holds the id LIVE: an unknown id, a detached-root binding, or a purely-retired id.
    None,
}

/// The id refuses to resolve to one root and the caller gave no `root` to disambiguate. Mapped, exactly like
/// `RootUnavailable` and `AbsenceUnverified`, in the `guarded` funnel (REST 409 `ambiguous_page_id` with the candidate
/// list) and the MCP catch funnel (an `ambiguousResult`); the permalink surfaces answer 300. `candidates` is the ranked
/// registered-root list, so every consumer emits the SAME order. `has_retired_candidate` is the same domain flag as
/// [`IdResolution::Ambiguous`] (no serialized key), so the mixed message can note a retired candidate.
// hazard 11: Kotlin throws this from GuardedReadFacade.kt:172, GuardedMutatingFacade.kt:167, :247 and :515, and
// GuardedProposalFacade.kt:123. The REST 409 funnel RouteSupport.kt:421 and the permalink 300 PermalinkRoute.kt:135
// contain it, and PlainbaseMcpServer.kt:351 maps it to the MCP result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AmbiguousPageId {
    pub id: PageId,
    pub candidates: Vec<RootName>,
    pub has_retired_candidate: bool,
}

impl fmt::Display for AmbiguousPageId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let candidates = self
            .candidates
            .iter()
            .map(RootName::value)
            .collect::<Vec<_>>()
            .join(", ");
        let retired = if self.has_retired_candidate {
            ", some of which have retired it"
        } else {
            ""
        };
        write!(
            f,
            "the page id '{}' is claimed by more than one root ({candidates}){retired}; name the root to disambiguate",
            self.id.value()
        )
    }
}

impl std::error::Error for AmbiguousPageId {}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "0197b1c0-5e2a-7b34-9c1d-2f6a8e4b7d01";

    fn notes() -> RootName {
        RootName::require("notes").unwrap()
    }

    #[test]
    fn the_ambiguous_message_names_the_candidates_in_rank_order() {
        let error = AmbiguousPageId {
            id: PageId::require(PAGE).unwrap(),
            candidates: vec![RootName::PRIMARY, notes()],
            has_retired_candidate: false,
        };
        assert_eq!(
            error.to_string(),
            format!(
                "the page id '{PAGE}' is claimed by more than one root (docs, notes); name the root to disambiguate"
            )
        );
    }

    #[test]
    fn the_mixed_case_adds_the_retired_clause_before_the_remedy() {
        let error = AmbiguousPageId {
            id: PageId::require(PAGE).unwrap(),
            candidates: vec![notes()],
            has_retired_candidate: true,
        };
        assert_eq!(
            error.to_string(),
            format!(
                "the page id '{PAGE}' is claimed by more than one root (notes), some of which have retired it; name the root to disambiguate"
            )
        );
    }

    #[test]
    fn the_resolution_variants_compare_by_their_fields() {
        assert_eq!(
            IdResolution::One { root: notes() },
            IdResolution::One { root: notes() }
        );
        assert_ne!(IdResolution::None, IdResolution::One { root: notes() });
    }
}
