//! Port of `server/src/main/kotlin/com/plainbase/frameworks/protocol/WriteConflictReason.kt`.

use indexmap::IndexSet;
use std::sync::LazyLock;

/// Frozen, additive-only drift reasons. `page_moved` is producer-reserved: no mover emits it yet,
/// and pinning it now means a future producer adds no new vocabulary.
/// ID, slug and redirect changes are 422 refusals with a code and field, never drift reasons.
pub struct WriteConflictReason;

impl WriteConflictReason {
    pub const CONTENT_CHANGED: &str = "content_changed";
    pub const PAGE_MOVED: &str = "page_moved";
    pub const PAGE_DELETED: &str = "page_deleted";

    /// Frozen reason set, pinned by the golden suite's reason-enum assertion.
    pub fn all() -> &'static IndexSet<&'static str> {
        // hazard 3: IndexSet preserves Kotlin setOf's insertion order and set equality.
        static ALL: LazyLock<IndexSet<&str>> = LazyLock::new(|| {
            IndexSet::from([
                WriteConflictReason::CONTENT_CHANGED,
                WriteConflictReason::PAGE_MOVED,
                WriteConflictReason::PAGE_DELETED,
            ])
        });
        &ALL
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_drift_reason_enum_is_exactly_content_changed_page_moved_page_deleted_id_changed_is_not_a_member()
     {
        let expected = IndexSet::from(["content_changed", "page_moved", "page_deleted"]);
        assert_eq!(WriteConflictReason::all(), &expected);
        assert!(!WriteConflictReason::all().contains("id_changed"));
    }

    #[test]
    fn reasons_keep_kotlin_insertion_order_without_duplicates() {
        assert_eq!(
            WriteConflictReason::all()
                .iter()
                .copied()
                .collect::<Vec<_>>(),
            ["content_changed", "page_moved", "page_deleted"]
        );
    }
}
