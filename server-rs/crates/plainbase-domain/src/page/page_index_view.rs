//! Port of `server/src/main/kotlin/com/plainbase/domain/page/PageIndexView.kt`.

use crate::content::TreePath;

/// The read-only lookup and URL seam the link resolver resolves against (PB-LINK-1). It exposes exactly the
/// questions resolution asks of the scanned page index, "does this path exist, and as what?" and "what is this
/// page's emitted URL?", and nothing else.
///
/// The published page index vends a root-scoped implementation of this over its snapshot, one per content root.
/// URL construction lives behind it, so the resolver only consumes the URL the view hands it. Tests stub it over a
/// fixture path set. Keeping this a trait is what lets the resolver be pure domain code with no dependency on the
/// index implementation or on any framework type.
///
/// All path keys are [`TreePath`]s (NFC by construction); the view re-derives no path semantics.
pub trait PageIndexView: Send + Sync {
    /// What an indexed path is, when present: the kind of the entry at `path`, or `None` if no such path is
    /// indexed (case-sensitive: the exact-match probe of link resolution). A path may be a page (a `.md` file), an
    /// asset (any other file), or a directory (a folder known to contain indexed entries).
    fn kind_of(&self, path: &TreePath) -> Option<EntryKind>;

    /// The page's canonical emitted URL: a `/{root}/...` path URL (root-qualified), or a `/p/{root}/{id}`
    /// permalink for a path-space collision loser. `page` MUST be a known page path (the caller resolved it first).
    fn page_url(&self, page: &TreePath) -> String;

    /// The asset's emitted URL: `/assets/{root}/{content-root-relative-path}`, NFC, RFC 3986 percent-encoded. The
    /// root slug is URL-safe by construction and never encoded. `asset` MUST be a known asset path.
    fn asset_url(&self, asset: &TreePath) -> String;

    /// The URL for an ordinary link to an asset. Images remain on the raw asset URL.
    fn asset_display_url(&self, asset: &TreePath) -> String {
        self.asset_url(asset)
    }

    /// Case-insensitive rescue candidates for `path`: the set of indexed paths whose value equals `path`'s value
    /// ignoring ASCII case. Used ONLY for broken-link classification (`broken_case_mismatch` for exactly one,
    /// `ambiguous` for two or more), never to silently resolve.
    ///
    /// The default returns an empty list, which **silently downgrades every rescue scan to `broken_missing`**: no
    /// `broken_case_mismatch` or `ambiguous` is ever produced. It is a default only so trivial stubs need not
    /// implement it. Any real index, and the fixture stub, MUST override it, or the rescue classification is a
    /// no-op. The port shape is frozen, so this stays a defaulted method rather than a required one; the obligation
    /// is documented instead.
    // hazard 4: the doc above says ASCII case, but both Kotlin implementers (`PageIndex.kt` SectionView and the test
    // `FixtureIndexStub`) compare `value.lowercase()`, the JDK's full Unicode mapping. The default does no case
    // mapping; an implementer follows `PageIndex.kt`, not this doc.
    fn case_insensitive_matches(&self, _path: &TreePath) -> Vec<TreePath> {
        Vec::new()
    }

    /// The rescue match count, capped at two because two or more matches are ambiguous.
    fn case_insensitive_match_count(&self, path: &TreePath) -> usize {
        self.case_insensitive_matches(path)
            .into_iter()
            .take(2)
            .count()
    }
}

/// What an indexed [`TreePath`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum EntryKind {
    Page,
    Asset,
    Directory,
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Stub;

    impl PageIndexView for Stub {
        fn kind_of(&self, _path: &TreePath) -> Option<EntryKind> {
            None
        }

        fn page_url(&self, page: &TreePath) -> String {
            format!("/docs/{}", page.value())
        }

        fn asset_url(&self, asset: &TreePath) -> String {
            format!("/assets/docs/{}", asset.value())
        }
    }

    // No Kotlin test exercises the defaults directly. The empty rescue scan is the silent downgrade the trait
    // documents: a stub that does not override it still compiles and reports nothing.
    #[test]
    fn default_methods_delegate_display_url_and_return_no_rescue_candidates() {
        let asset = TreePath::require("img/logo.png").expect("valid path");
        assert_eq!(Stub.asset_display_url(&asset), "/assets/docs/img/logo.png");
        assert!(Stub.case_insensitive_matches(&asset).is_empty());
    }
}
