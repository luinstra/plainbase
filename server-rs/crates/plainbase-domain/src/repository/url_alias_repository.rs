//! Port of `server/src/main/kotlin/com/plainbase/domain/repository/UrlAliasRepository.kt`.

use crate::repository::StoreError;
use crate::root::{RootedPageId, RootedPath};

/// Persistence port for the URL alias registry, keyed by (root, path).
///
/// An alias maps an old canonical URL path (the NFC-slugified, ROOT-relative path: the tail after `/{root}/`, carried
/// as a [`RootedPath`] whose segments are URL slugs rather than filenames) to the [`RootedPageId`] that used to live
/// there. URL space is per root, so the same old path may alias different pages under different roots, and the target
/// may live in a DIFFERENT root than the URL path does (its [`RootedPageId`] carries the target's own root). Alias URLs
/// 301 to the page's current canonical URL.
///
/// **Chains collapse on write, by construction:** [`register`](Self::register) accepts only a [`RootedPageId`], so an
/// alias can never point at another alias. After any number of moves, every recorded old path resolves to the page in
/// one hop.
///
/// **Population is not this port's job:** rows are written by the `IndexBuilder` (move, rename and slug-change
/// detection) and `redirect_from` registration; this port is the persistence machinery only.
///
/// Documented derived-state exception: the registry is app state in DATA_DIR and NOT rebuildable from the tree alone.
/// Losing DATA_DIR loses old-URL continuity; canonical URLs and `/p/{root}/{id}` permalinks are unaffected.
pub trait UrlAliasRepository: Send + Sync {
    /// Registers `path` as an alias of the page `target`, replacing any alias previously at that rooted path.
    /// Stores both id and target root as supplied without validating that the target exists.
    fn register(&self, path: &RootedPath, target: &RootedPageId) -> Result<(), StoreError>;

    /// The rooted page aliased at `path`, or `None` when no alias claims it.
    fn find(&self, path: &RootedPath) -> Result<Option<RootedPageId>, StoreError>;

    /// Every registered alias, for the in-memory registry load and tests, with no promised order.
    fn aliases(&self) -> Result<Vec<UrlAlias>, StoreError>;

    /// Drops the alias shadowed by a live canonical page at `canonical_path` (a live canonical path always wins over an
    /// alias claiming the same path, within its root) and returns it, or `None` when no alias was shadowed. The caller
    /// records the corresponding `redirect_conflict` issue: that pairing is pinned by the repository tests and exercised
    /// by the `IndexBuilder`.
    /// The caller establishes shadowing; the adapter only reads and deletes the alias at this path atomically, with
    /// no check for a live canonical page.
    // The store reads and deletes in its own transaction (SqlDelightUrlAliasRepository.kt:32). It joins no unit of
    // work: from inside a transaction body it is the store's same-thread `Err`.
    fn drop_shadowed(&self, canonical_path: &RootedPath) -> Result<Option<UrlAlias>, StoreError>;
}

/// One `url_alias` row: the old canonical URL `path` belongs to the page `target` (its own root and id).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UrlAlias {
    pub path: RootedPath,
    pub target: RootedPageId,
}
