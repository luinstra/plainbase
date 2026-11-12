//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/DiscussionIndex.kt`.

use std::error::Error;

use super::{DiscussionId, EntriesRead};
use crate::page::PageId;
use crate::root::RootName;
use crate::service::{DiscussionReadFailed, RootStoreError};

/// Rebuildable read and publication seam for discussions; the files remain authoritative.
pub trait DiscussionIndex: Send + Sync {
    // hazard 11: Kotlin's one implementation throws only `DiscussionReadFailed` (SyncedDiscussionIndex.kt:32, :41),
    // apart from the not-a-scope-root `IllegalArgumentException` of `DiscussionSyncState`, which marks a bug. Neither
    // DiscussionWriter.kt:164 nor `write` (:133-143) nor GuardedDiscussionFacade.kt:192 catches it; REST's `guarded`
    // (RouteSupport.kt:453) answers 503 `content_unreadable` and MCP (PlainbaseMcpServer.kt:223) `CONTENT_UNREADABLE`.
    // A broader error type would lose that distinction, so this keeps the ported type.
    fn page_discussion_count(
        &self,
        root: &RootName,
        page_id: PageId,
    ) -> Result<i32, DiscussionReadFailed>;

    /// Derives the row from `read` and writes it; `marker_changed` drops the cached anchor match.
    // hazard 11: Kotlin throws a persistence failure, `IllegalStateException` for an Unknown read
    // (SyncedDiscussionIndex.kt:26), a store stamp IOException (LocalDiscussionStore.kt:955), `RootUnavailable` from
    // the store, or a scope refusal from sync.current (SyncedDiscussionIndex.kt:21). DiscussionWriter.kt:595-603
    // contains every one with `publishFailed`, and rethrows only `RootUnavailable`. So the store's
    // `RootStoreError::Unavailable` stays on top, and the others arrive as `RootStoreError::Other`.
    fn publish(
        &self,
        root: &RootName,
        id: &DiscussionId,
        marker_changed: bool,
        read: &mut dyn FnMut() -> Result<EntriesRead, RootStoreError>,
    ) -> Result<(), RootStoreError>;

    /// Records that publishing failed. Kotlin's implementation swallows any failure of its own here, so the write
    /// result is never obscured (SyncedDiscussionIndex.kt:46-50).
    fn publish_failed(&self, root: &RootName, cause: &dyn Error);
}

#[cfg(test)]
mod tests {
    use super::*;

    // Not in the Kotlin suite.
    #[test]
    fn port_is_object_safe_and_send_sync() {
        fn assert_send_sync<T: ?Sized + Send + Sync>() {}
        assert_send_sync::<dyn DiscussionIndex>();
        let _unused: Option<Box<dyn DiscussionIndex>> = None;
    }
}
