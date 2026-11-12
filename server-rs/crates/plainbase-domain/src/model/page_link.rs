//! Port of `server/src/main/kotlin/com/plainbase/domain/model/PageLink.kt`.

use crate::model::LinkOutcome;

/// One link or image occurrence on a rendered page: the raw `target` exactly as written in the Markdown, the
/// link's `text` content (alt text for images, the address for autolinks), and the [`LinkOutcome`] the resolver
/// produced at render time.
///
/// This is the link checker's unit of input. Outcomes are resolved exactly once, during render, and aggregated
/// straight off the published index. The checker never re-resolves, so `target` and `text` must be captured here
/// or the broken-link report could not name what broke.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PageLink {
    pub target: String,
    pub text: String,
    pub outcome: LinkOutcome,
}
