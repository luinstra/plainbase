//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/DiscussionWatchSink.kt`.

use crate::discussion::DiscussionId;

/// Receives the file watcher's discussion events. On the thread that calls `DiscussionWatcher.start`, the watcher
/// builds each root's sink (`DiscussionWatcher.kt:56`) and calls `collection_changed` once per root (`:76-79`),
/// before its worker thread exists (`:80`). Every later call comes from that worker, so a sink must be `Send`.
// hazard 11: Kotlin throws; DiscussionWatcher.kt:164-169 wraps `discussionChanged` and :309-312 wraps
// `collectionChanged` in `runCatching`, rethrows only `Error`, and logs a warning. Each sink call is contained, so
// a failing sink does not stop the watcher or its later events. These methods return `()`, so the watcher port
// must contain a sink failure at the call site (catch the unwind and log at warn). Do not `.expect()` the call.
pub trait DiscussionWatchSink: Send + Sync {
    fn discussion_changed(&self, id: &DiscussionId);
    fn collection_changed(&self);
}
