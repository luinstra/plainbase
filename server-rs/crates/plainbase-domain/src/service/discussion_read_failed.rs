//! Port of `server/src/main/kotlin/com/plainbase/domain/service/DiscussionReadFailed.kt`.

use std::error::Error;

use crate::root::RootName;

/// A discussion read could not complete for `root`. `reason` is the operator-facing cause; `cause` is the underlying
/// failure, if there was one. Kotlin's `failure.message` is the full display text, which is `to_string()` here, not
/// `reason`: callers that re-wrap the message must use `to_string()`, or the prefix is lost.
// hazard 11: Kotlin throws this from SyncedDiscussionIndex.kt:32 and :41, AnchorPrecompute.kt:273 and :276,
// AnchorMatches.kt:112, :122 and :128, DiscussionReadProjection.kt:260, and DiscussionReads.kt.
// DiscussionReads.kt:206 and :541 catch it and rethrow a new
// one with the same root at :212 and :547, and DiscussionReads.kt:505 rethrows the same one. It reaches the wire at the
// route catch-all RouteSupport.kt:453, which answers 503 CONTENT_UNREADABLE, and at PlainbaseMcpServer.kt:223, which
// maps it to CONTENT_UNREADABLE.
#[derive(Debug, thiserror::Error)]
#[error("discussion read failed for root {root}: {reason}")]
pub struct DiscussionReadFailed {
    pub root: RootName,
    pub reason: String,
    #[source]
    cause: Option<Box<dyn Error + Send + Sync + 'static>>,
}

impl DiscussionReadFailed {
    pub fn new(root: RootName, reason: impl Into<String>) -> Self {
        Self {
            root,
            reason: reason.into(),
            cause: None,
        }
    }

    /// A failure with the underlying error kept as its `source`.
    pub fn with_cause(
        root: RootName,
        reason: impl Into<String>,
        cause: impl Into<Box<dyn Error + Send + Sync + 'static>>,
    ) -> Self {
        Self {
            root,
            reason: reason.into(),
            cause: Some(cause.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notes() -> RootName {
        RootName::require("notes").unwrap()
    }

    #[test]
    fn the_message_names_the_root_and_the_reason() {
        let failure = DiscussionReadFailed::new(RootName::PRIMARY, "unsynced");
        assert_eq!(
            failure.to_string(),
            "discussion read failed for root docs: unsynced"
        );
        assert_eq!(failure.root, RootName::PRIMARY);
        assert!(failure.source().is_none());
    }

    #[test]
    fn a_cause_is_the_source_and_is_not_part_of_the_message() {
        let cause = std::io::Error::other("marker unreadable");
        let failure = DiscussionReadFailed::with_cause(notes(), "marker failed", cause);
        assert_eq!(
            failure.to_string(),
            "discussion read failed for root notes: marker failed"
        );
        let source = failure.source().expect("the cause is kept as the source");
        assert_eq!(source.to_string(), "marker unreadable");
    }
}
