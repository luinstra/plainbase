//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/DiscussionWatchSink.kt`.

use crate::discussion::DiscussionId;

/// Receives discussion events. The thread starting DiscussionWatcher builds each root's sink and calls
/// collection_changed once per root before creating the worker. All later calls come from the worker,
/// so a sink must be Send.
// A failed sink must not stop the watcher or later events. The JVM watcher contains ordinary exceptions,
// propagates only fatal Error values and logs a warning. These methods return (), so the Rust watcher
// must catch an unwind and warn at the call site rather than expect the call to succeed.
pub trait DiscussionWatchSink: Send + Sync {
    fn discussion_changed(&self, id: &DiscussionId);
    fn collection_changed(&self);
}
