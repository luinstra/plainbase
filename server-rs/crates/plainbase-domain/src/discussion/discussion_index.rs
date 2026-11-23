//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/DiscussionIndex.kt`.

use std::error::Error;

use super::{DiscussionId, EntriesRead};
use crate::page::PageId;
use crate::root::RootName;
use crate::service::{DiscussionReadFailed, DiscussionSyncStateError, RootStoreError};

/// `Scope` reaches the request catch-all (HTTP 500 or MCP internal error).
/// `Read` reaches the HTTP 503 `content_unreadable` path.
#[derive(Debug, thiserror::Error)]
pub enum DiscussionCountError {
    #[error(transparent)]
    Scope(#[from] DiscussionSyncStateError),
    #[error(transparent)]
    Read(#[from] DiscussionReadFailed),
}

/// Rebuildable read and publication seam for discussions; the files remain authoritative.
pub trait DiscussionIndex: Send + Sync {
    fn page_discussion_count(
        &self,
        root: &RootName,
        page_id: PageId,
    ) -> Result<i32, DiscussionCountError>;

    /// Derives the row from `read` and writes it; `marker_changed` drops the cached anchor match.
    // Publication can fail on persistence, an Unknown read, stamp IO, root unavailability or sync scope.
    // DiscussionWriter records each failure with publish_failed, then propagates only root unavailability.
    // Keep RootStoreError::Unavailable distinct; the other publication failures use Other.
    fn publish(
        &self,
        root: &RootName,
        id: &DiscussionId,
        marker_changed: bool,
        read: &mut dyn FnMut() -> Result<EntriesRead, RootStoreError>,
    ) -> Result<(), RootStoreError>;

    /// Records that publishing failed, containing any failure of this notification so the write result is preserved.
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
