//! Port of `server/src/main/kotlin/com/plainbase/domain/service/ReadFacade.kt`.

use std::sync::Arc;

use super::link_checker::LinkReport;
use super::page_service::{PageHtmlPayload, PagePayload};
use super::policy_service::ServiceError;
use crate::content::TreePath;
use crate::history::{Commit, FileDiff};
use crate::page::{IndexedPage, PageId, PageIndex};
use crate::principal::Principal;
use crate::render::RenderedPage;
use crate::root::{RootName, RootedPath};

/// The guarded READ surface, the one choke point for reads. Every method takes a [`Principal`] and calls
/// `PolicyService.checkRead` FIRST, which fails with `AccessDenied` on deny, BEFORE any snapshot or membership work, so a
/// read never leaks page existence to an anonymous caller. It then delegates to the underlying read services. A read route
/// cannot reach a mutator through this trait (interface segregation). The action and resource pair is INTRINSIC to each
/// method, so the route never passes an action, and REST and MCP get the identical check.
///
/// Availability (ADR-0011 D5): the interface rule is that every method fails with `RootUnavailable` AFTER its read check
/// has passed, never before, when the root it resolves is not serving. The gate order is not an implementation detail:
/// authn precedes topology, so an anonymous prober's answer is byte-identical on every surface and availability cannot
/// leak. [`ReadFacade::current_snapshot`] is the deliberate exception. [`ReadFacade::git_enabled`] and
/// [`ReadFacade::tree`] also skip the gate in the impl, and their `# Errors` notes say so.
///
/// The impl (Kotlin's `GuardedReadFacade`) lives on the frameworks side because the `AccessDenied` to HTTP-status mapping is
/// a frameworks concern. It holds the raw read services and the policy service as PRIVATE deps. Not ported yet.
///
/// Every method fails with a `ServiceError`. Every method except [`ReadFacade::git_enabled`] can also fail with
/// `Internal`: in enforced mode the read check looks up a human's role or an agent's token mode in the app DB, and the
/// id-addressed and alias reads consult the id_map, either of which can fail. The `# Errors` note on each method lists
/// the other variants it can produce, and any further `Internal` source.
pub trait ReadFacade: Send + Sync {
    /// The full page payload for `id`, or `None`. `root` is the optional `?root=` pin: `None` resolves the owning root
    /// id_map-first (a bare read). A present pin is coherent-stale on a snapshot hit and durable-validated on a miss. An
    /// unregistered or non-owner pin resolves to `None` (404) AFTER the read check. A bare id held by more than one root is
    /// an `AmbiguousPageId` (the funnel's 409).
    ///
    /// # Errors
    /// `Denied` from the read check. `RootUnavailable` when the resolved root is not serving. `AbsenceUnverified` when the
    /// id is still bound to the resolved root but the snapshot lacks the page. `AmbiguousPageId` for a bare id (no pin)
    /// that more than one root holds.
    // hazard 11: Kotlin throws these out of GuardedReadFacade.pageById. The REST route runs inside `guarded`
    // (RouteSupport.kt:372-456), which maps `Denied` to 401/403, `AmbiguousPageId` to 409, `RootUnavailable` to 503 and
    // `AbsenceUnverified` to 503 `absence_unverified`. The permalink route takes the same `AmbiguousPageId` from its second
    // read and answers 300 (PermalinkRoute.kt:135). MCP maps them at PlainbaseMcpServer.kt:348-351. Anything else reaches
    // the catch-all 500 (KtorServer.kt:593-614).
    fn page_by_id(
        &self,
        principal: &Principal,
        id: PageId,
        root: Option<&RootName>,
    ) -> Result<Option<PagePayload>, ServiceError>;

    /// The page at `root`'s canonical-or-alias URL `path` (the route-parsed root segment), or `None` (the by-path rules).
    ///
    /// # Errors
    /// `Denied` from the read check. `RootUnavailable` when `root`, or the root of the page an alias resolves to, is not
    /// serving. `AbsenceUnverified` when an alias miss targets a page still bound to a serving root with no witnessed bytes.
    // hazard 11: Kotlin throws these out of GuardedReadFacade.pageByUrlPath. Both callers run inside `guarded`
    // (RouteSupport.kt:372-456), which answers as for `page_by_id`: the by-path route (PageRoutes.kt:69) and the Markdown
    // branch of the root-content route (RootContentRoute.kt:58). Anything else reaches the catch-all 500
    // (KtorServer.kt:593-614).
    fn page_by_url_path(
        &self,
        principal: &Principal,
        root: &RootName,
        path: &TreePath,
    ) -> Result<Option<PagePayload>, ServiceError>;

    /// The rendered HTML payload for `id`, or `None`. `root` is the `?root=` pin (see [`ReadFacade::page_by_id`]).
    ///
    /// # Errors
    /// `Denied` from the read check. `RootUnavailable` when the resolved root is not serving. `AbsenceUnverified` when the
    /// id is still bound to the resolved root but the snapshot lacks the page. `AmbiguousPageId` for a bare id (no pin)
    /// that more than one root holds.
    // hazard 11: Kotlin throws these out of GuardedReadFacade.pageHtml. The route runs inside `guarded` (RouteSupport.kt:372-456),
    // as for `page_by_id`. Anything else reaches the catch-all 500 (KtorServer.kt:593-614).
    fn page_html(
        &self,
        principal: &Principal,
        id: PageId,
        root: Option<&RootName>,
    ) -> Result<Option<PageHtmlPayload>, ServiceError>;

    /// The broken links and anchors ON the page `id`: a read-FIRST gated, per-page view of the EXISTING whole-index
    /// `LinkChecker` report (filtered to this page). `None` when `id` is unknown. The read check fired first, so a denied
    /// caller cannot tell unknown from known. NOT a re-checker: it aggregates the one render-time resolution model,
    /// exactly like the whole-tree gate. `root` is the `?root=` pin (see [`ReadFacade::page_by_id`]).
    ///
    /// # Errors
    /// `Denied` from the read check. `RootUnavailable` when the resolved root is not serving. `AbsenceUnverified` when the
    /// id is still bound to the resolved root but the snapshot lacks the page. `AmbiguousPageId` for a bare id (no pin)
    /// that more than one root holds.
    // hazard 11: Kotlin throws these out of GuardedReadFacade.validateLinks. The route runs inside `guarded`
    // (RouteSupport.kt:372-456), as for `page_by_id`. Anything else reaches the catch-all 500 (KtorServer.kt:593-614). The
    // MCP tool (PlainbaseMcpServer.kt:117) maps them at :346-356.
    fn validate_links(
        &self,
        principal: &Principal,
        id: PageId,
        root: Option<&RootName>,
    ) -> Result<Option<LinkReport>, ServiceError>;

    /// The page `id`'s metadata projection: id, path, url, content hash, commit, title and headings, all from the published
    /// snapshot (no disk read). The read check runs first, and `None` is returned when `id` is unknown. Headings are in
    /// document order. Returns the domain [`IndexedPage`] (the route projects it). `root` is the `?root=` pin (see
    /// [`ReadFacade::page_by_id`]).
    ///
    /// # Errors
    /// `Denied` from the read check. `RootUnavailable` when the resolved root is not serving. `AbsenceUnverified` when the
    /// id is still bound to the resolved root but the snapshot lacks the page. `AmbiguousPageId` for a bare id (no pin)
    /// that more than one root holds.
    // hazard 11: Kotlin throws these out of GuardedReadFacade.pageMetadata. The route runs inside `guarded`
    // (RouteSupport.kt:372-456), as for `page_by_id`. Anything else reaches the catch-all 500 (KtorServer.kt:593-614). The
    // MCP tool (PlainbaseMcpServer.kt:109) maps them at :346-356.
    fn page_metadata(
        &self,
        principal: &Principal,
        id: PageId,
        root: Option<&RootName>,
    ) -> Result<Option<IndexedPage>, ServiceError>;

    /// The search over the published snapshot. `q`, `limit` and `offset` are the raw request strings, passed to the search
    /// grammar unchanged. `root` is the optional `?root=` pin.
    ///
    /// # Errors
    /// `Denied` from the read check. `RootUnavailable` when a pinned `root` is not serving. A pinned root that is not
    /// registered is an `Ok` outcome (the search's invalid-root variant), not an error. A hit on a root that is not serving
    /// is dropped at assembly, not raised, and the total still counts the engine's hits (ADR-0011 D5). `Internal` for a
    /// search-provider store failure.
    // hazard 11: Kotlin throws the provider's StoreError through here (GuardedReadFacade.kt:224 passes it on). The REST
    // catch-all answers 500 (KtorServer.kt:605-614), and the MCP search tool answers the `internal` tool error
    // (PlainbaseMcpServer.kt:87, :341-356).
    fn search(
        &self,
        principal: &Principal,
        q: Option<&str>,
        limit: Option<&str>,
        offset: Option<&str>,
        root: Option<&RootName>,
    ) -> Result<super::search_service::Outcome, ServiceError>;

    /// The memoized `/api/v1/tree` JSON for the current published snapshot.
    ///
    /// # Errors
    /// `Denied` from the read check. No `RootUnavailable`: the impl does not gate on availability; it names no root and
    /// answers the memoized tree JSON.
    // hazard 11: Kotlin throws `AccessDenied` out of GuardedReadFacade.tree. The route runs inside `guarded`
    // (RouteSupport.kt:372-456), which maps it to 401/403. A store failure from the read check's role or token lookup
    // reaches the catch-all 500 (KtorServer.kt:593-614).
    fn tree(&self, principal: &Principal) -> Result<String, ServiceError>;

    /// A read-only render of a submitted buffer against `root`'s view of the published snapshot.
    ///
    /// # Errors
    /// `Denied` from the read check. `RootUnavailable` when `root` is not serving.
    // hazard 11: Kotlin throws these out of GuardedReadFacade.preview. The route runs inside `guarded` (RouteSupport.kt:372-456).
    fn preview(
        &self,
        principal: &Principal,
        root: &RootName,
        source_path: &TreePath,
        bytes: &[u8],
    ) -> Result<RenderedPage, ServiceError>;

    /// `root`'s history for `path`. History is per-root topology, so the page's root selects the provider.
    ///
    /// # Errors
    /// `Denied` from the read check. `RootUnavailable` when `root` is not serving, or when it is lost during the git call
    /// (the root-loss boundary marks it). `Internal` for a git failure on a live root, which carries the git adapter's
    /// error as its source.
    // hazard 11: Kotlin throws these out of GuardedReadFacade.history, through `RootLossClassifier.guarding` (:247). The
    // history route (HistoryRoutes.kt:56) runs inside `guarded` (RouteSupport.kt:372-456) with no unknown-revision catch
    // of its own, so every `Internal` reaches the catch-all 500 (KtorServer.kt:593-614).
    fn history(
        &self,
        principal: &Principal,
        root: &RootName,
        path: &TreePath,
        limit: i32,
    ) -> Result<Vec<Commit>, ServiceError>;

    /// The unified diff of `path` between the revisions `from` and `to` in `root`.
    ///
    /// # Errors
    /// `Denied` from the read check. `RootUnavailable` when `root` is not serving, or when it is lost during the git call.
    /// `Internal` for a git failure on a live root, as for [`ReadFacade::history`].
    // hazard 11: Kotlin throws these out of GuardedReadFacade.diff, through `RootLossClassifier.guarding` (:253). The diff
    // route catches the git adapter's unknown-revision error around this call alone (HistoryRoutes.kt:81-86) and answers
    // 404, so its port must find that error in the `Internal` source chain. Other `Internal` values reach the catch-all
    // 500 (KtorServer.kt:593-614).
    fn diff(
        &self,
        principal: &Principal,
        root: &RootName,
        from: &str,
        to: &str,
        path: &TreePath,
    ) -> Result<FileDiff, ServiceError>;

    /// Whether `root`'s history layer is Git-backed (the `git_enabled` flag). Intentionally NOT gated by the read check: it is
    /// a server CAPABILITY flag, not page existence, so it leaks nothing about the content tree. `principal` is kept only for
    /// signature uniformity with the gated reads above. The impl ignores it, so do NOT read it as enforced.
    ///
    /// It is PER-ROOT, like the history reads it accompanies. History is per-root topology, so a flag read off MAIN would
    /// hide an extra root's real history whenever main is `off`, and advertise history an extra does not have whenever only
    /// main is on. The `/history` and `/diff` responses pair the flag with commits from the PAGE's provider, so both must
    /// come from the same root or the pair contradicts itself.
    ///
    /// # Errors
    /// No `Denied`, because the principal is not checked. No `RootUnavailable` either: the impl does not run the
    /// availability gate and answers from the root's provider flag directly (GuardedReadFacade.kt:260), which contradicts
    /// the interface-level rule. A root that is not registered is a wiring fault, not an error: the Rust per-root lookup
    /// panics (history_providers.rs).
    fn git_enabled(&self, principal: &Principal, root: &RootName) -> Result<bool, ServiceError>;

    /// A content-tree asset read under `root` (the route-parsed root segment). The read check fires BEFORE membership, so
    /// existence never leaks.
    ///
    /// The asset route does an UPFRONT embedded-bundle lookup (bundle-wins) BEFORE calling this, so a request that names a
    /// real `static/assets/` bundle file is served the bundle and never reaches here. `asset_read` only decides the outcome
    /// for NON-bundle paths. The outcome still SEPARATES "not a content asset" from "indexed but the on-disk file vanished"
    /// ([`AssetReadOutcome::NotContentAsset`] vs [`AssetReadOutcome::IndexedButMissing`]). Both are genuine 404 misses for a
    /// non-bundle path, and the route maps each to a plain 404, because the disk is the source of truth.
    ///
    /// # Errors
    /// `Denied` from the read check. `RootUnavailable` when `root` is not serving, or when the root goes down during the
    /// content read. `Internal` when the content read fails with an I/O error on a root that is still serving (Kotlin's
    /// LocalContentStore.kt:265 rethrows it).
    // hazard 11: Kotlin throws these out of GuardedReadFacade.assetRead. The asset route runs inside `guarded`
    // (RouteSupport.kt:372-456), as for `page_by_id`.
    fn asset_read(
        &self,
        principal: &Principal,
        root: &RootName,
        path: &TreePath,
    ) -> Result<AssetReadOutcome, ServiceError>;

    /// The current published snapshot. The read check runs first, so a resolve's existence is not revealed to an anonymous
    /// caller. `resource` names the lookup for the audit-free read gate.
    ///
    /// This is the ONE read that deliberately does NOT availability-gate. It returns the WHOLE snapshot, carried sections
    /// and all, so there is no single root to gate on, and the CALLER owns the per-root gate. Its only route caller is the
    /// post-create outcome renderer, whose created page's root just passed the WRITE gate. Every other route-side snapshot
    /// walk moved behind a dedicated, gated facade method ([`ReadFacade::browse_target`], [`ReadFacade::permalink`]). Any
    /// future root-scoped resolution must follow that precedent rather than reach in here.
    ///
    /// # Errors
    /// `Denied` from the read check. No `RootUnavailable`, by design (see above).
    // hazard 11: Kotlin throws `AccessDenied` out of GuardedReadFacade.currentSnapshot. The route runs inside `guarded`
    // (RouteSupport.kt:372-456), which maps it to 401/403. A store failure from the read check's role or token lookup
    // reaches the catch-all 500 (KtorServer.kt:593-614).
    fn current_snapshot(
        &self,
        principal: &Principal,
        resource: &str,
    ) -> Result<Arc<PageIndex>, ServiceError>;

    /// The `/{root}/{path}` 301 alias-redirect target under `root`: the page's current canonical URL, or its permalink for
    /// a collision loser. It is `None` when there is no LIVE alias OR the principal may not read the target.
    ///
    /// Returning `None` on a DENY, rather than an error, is deliberate. The `rootContentRoutes` shell-fallback arm is
    /// PUBLIC, so an unauthorized caller must fall through to the shell EXACTLY like any unknown path. A 401 here would itself
    /// leak that an alias exists. A live canonical path shadows an alias.
    ///
    /// An alias is NOT root-local: it resolves to a page ID, and that page may live in a DIFFERENT root than the one the
    /// route named. When that root is unavailable the redirect STILL fires, to the target's permalink if it has no canonical
    /// URL to offer, and the target surface answers the 503. This is a documented, accepted two-step. The point is that a
    /// caller lands on an honest "this root is down", never on a soft 404 that says the page is gone.
    ///
    /// # Errors
    /// A deny is `Ok(None)`, never `Denied`. `RootUnavailable` when the route's own `root` is not serving: the impl throws it
    /// after the read check, and the route catches it and serves the shell (RootContentRoute.kt:66-70). An unavailable
    /// TARGET root does not error here (see above).
    // hazard 11: Kotlin throws `RootUnavailable` out of GuardedReadFacade.resolveRootContentRedirect. RootContentRoute.kt:68
    // catches it and falls back to the shell. The deny catch (GuardedReadFacade.kt:354) takes `AccessDenied` only, so a
    // store failure from the read check or `bindsLive` passes through `guarded` (RouteSupport.kt:372-456) to the catch-all
    // 500 (KtorServer.kt:593-614).
    fn resolve_root_content_redirect(
        &self,
        principal: &Principal,
        root: &RootName,
        path: &TreePath,
    ) -> Result<Option<String>, ServiceError>;

    /// The `/browse/{root}/{file-path}` redirect target: the page's canonical URL, or its permalink for a collision loser.
    /// `None` is a miss, and the route answers 404.
    ///
    /// This is a gated facade operation rather than a route-side `current_snapshot` walk, precisely so it CAN
    /// availability-gate. A route-side walk would have redirected to a carried-forward page in a root that answers 503
    /// everywhere else. It is genuinely root-parameterized: it resolves through `by_path` alone, with no alias and no id
    /// resolution, so it gates on the route's root directly and needs no id_map fallback.
    ///
    /// # Errors
    /// `Denied` from the read check. `RootUnavailable` when `root` is not serving.
    // hazard 11: Kotlin throws these out of GuardedReadFacade.browseTarget. The route runs inside `guarded` (RouteSupport.kt:372-456).
    fn browse_target(
        &self,
        principal: &Principal,
        root: &RootName,
        path: &TreePath,
    ) -> Result<Option<String>, ServiceError>;

    /// The BARE `/p/{id}`: the permanent ID permalink's resolution, the durability layer for page ids. It is ONE facade
    /// operation, so the route keeps only its 302, shell and 400 mapping.
    ///
    /// The truth table runs after the read check, and it is id_map-FIRST. The DURABLE claimant decides the owning root,
    /// never the snapshot. A root that has been unavailable SINCE BOOT was never scanned this process, so its pages are in
    /// no section, and a snapshot-first resolution would answer 404 for every one of them.
    ///
    /// With exactly one live registered claimant, the root's availability is gated: an UNAVAILABLE one fails with 503
    /// `root_unavailable`. A page still BOUND there but absent from the snapshot fails with 503 `absence_unverified`. It is a
    /// page the last pass could not read, and absence must not be reported as gone unless it is proven. A page that IS in
    /// the snapshot is [`PermalinkResolution::Found`], or [`PermalinkResolution::LoserNoUrl`] for a path-space collision
    /// loser whose permalink IS its only human URL. More than one live claimant is [`PermalinkResolution::Ambiguous`] (the
    /// route's 300).
    ///
    /// No live claimant falls through to TOMBSTONES. This includes a binding under a DETACHED root, since the resolver
    /// filters its candidates to REGISTERED roots (the boot WARN is a detached root's visibility). Exactly one retired
    /// claimant is [`PermalinkResolution::Retired`] (410, naming the last-known path). More than one is `Ambiguous`, and none
    /// at all is [`PermalinkResolution::Unknown`] (404).
    ///
    /// There is deliberately NO unavailable variant. The unavailable arms fail like every other facade method, so the 503 is
    /// mapped in ONE place instead of being re-minted route-side.
    ///
    /// # Errors
    /// `Denied` from the read check. `RootUnavailable` for an unavailable live claimant. `AbsenceUnverified` for a page still
    /// bound to a root but missing from the snapshot.
    // hazard 11: Kotlin throws these out of GuardedReadFacade.permalink. The permalink route runs inside `guarded`
    // (RouteSupport.kt:372-456), as for `page_by_id`.
    fn permalink(
        &self,
        principal: &Principal,
        id: PageId,
    ) -> Result<PermalinkResolution, ServiceError>;

    /// `/p/{root}/{id}`: the ROOT-PINNED permalink resolution. It is a COHERENT-STALE, snapshot-first, PRESENT read, with a
    /// durable `id_map` consult only on a snapshot miss. An unregistered or detached `root` resolves to
    /// [`PermalinkResolution::Unknown`] (404) AFTER the read check. A snapshot hit under an available root is
    /// [`PermalinkResolution::Found`] or [`PermalinkResolution::LoserNoUrl`]. A live-binding miss fails with 503, as in
    /// [`ReadFacade::permalink`]. A tombstone under `root` is [`PermalinkResolution::Retired`] (410), carrying `live_elsewhere`
    /// (the other registered roots still holding the id) for the route's `rel="alternate"` hints. It never emits
    /// [`PermalinkResolution::Ambiguous`], because the root is already named.
    ///
    /// # Errors
    /// `Denied` from the read check. `RootUnavailable` when `root` is not serving and either its snapshot section holds
    /// the page or it still binds the id live; a down `root` with neither answers `Ok(Retired)` or `Ok(Unknown)`.
    /// `AbsenceUnverified` for a live-binding miss, as for [`ReadFacade::permalink`].
    // hazard 11: Kotlin throws these out of GuardedReadFacade.permalinkAt. The pinned permalink route runs inside `guarded`
    // (RouteSupport.kt:372-456), as for `page_by_id`.
    fn permalink_at(
        &self,
        principal: &Principal,
        root: &RootName,
        id: PageId,
    ) -> Result<PermalinkResolution, ServiceError>;
}

/// The outcome of [`ReadFacade::permalink`] and [`ReadFacade::permalink_at`]. The route maps each domain state to its
/// protocol response.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PermalinkResolution {
    /// The page's current canonical URL: a 302, never a 301, because the target moves with the page.
    Found { url: String },
    /// A path-space collision loser: no canonical URL exists, so the permalink itself is its durable human URL.
    LoserNoUrl,
    /// The binding was RETIRED (a tombstone): 410 Gone, naming the last-known path. The 410 is honest now, because the id
    /// was deleted from this root. It is not permanent, because the same `(root, path)` may reclaim the id, and the id may
    /// already be live in `live_elsewhere`. The route therefore sends `Cache-Control: no-store` and exposes the live holders
    /// as `Link: rel="alternate"` hints.
    ///
    /// Kotlin's route names this subtype in the `respondRetired` signature, so it is its own type.
    Retired(Retired),
    /// No such page, here or in the persisted bindings: a 404.
    Unknown,
    /// The bare id refuses to resolve to one root. The permalink route answers 300 Multiple Choices with one
    /// `Link: rel="alternate"` per candidate, in rank order. This happens when 2 or more live roots hold the id, or when a
    /// live root holds it alongside a registered tombstone (the fail-closed mixed case), or when 2 or more roots hold a
    /// tombstone for it. Only the bare `permalink` produces it, never `permalink_at`, which is already root-pinned.
    /// `has_retired_candidate` is a DOMAIN flag only, with no serialized key: true when a candidate holds a tombstone, so the
    /// 300 body can note it.
    Ambiguous {
        candidates: Vec<RootName>,
        has_retired_candidate: bool,
    },
}

/// The payload of [`PermalinkResolution::Retired`]. Kotlin's `liveElsewhere` defaults to an empty list, and no Kotlin
/// caller relies on that default, so every construction names it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Retired {
    pub last_known_path: RootedPath,
    pub live_elsewhere: Vec<RootName>,
}

/// The outcome of [`ReadFacade::asset_read`] for a NON-bundle path. A real bundle name is served upfront by the route's
/// bundle-wins check and never reaches here. This still SEPARATES content-tree MEMBERSHIP from the disk READ, so "this path
/// isn't a content asset" never conflates with "an indexed asset's file vanished". With bundle-wins, both
/// [`AssetReadOutcome::NotContentAsset`] and [`AssetReadOutcome::IndexedButMissing`] are genuine 404 misses. The route maps
/// each to a plain 404, because the disk is the source of truth.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetReadOutcome {
    /// The path is not in the content tree's asset set (and is not a bundle name): a 404 miss.
    NotContentAsset,
    // hazard 13: Kotlin overrides equals to compare `bytes` by content (`contentEquals`, ReadFacade.kt:226), not by array
    // identity. The derived PartialEq over `Vec<u8>` compares by content too, so both answer the same way.
    // hazard 14: Kotlin's hashCode is `bytes.contentHashCode()` (ReadFacade.kt:228). Its numeric value is not reproduced.
    // No Kotlin code hashes or collects an AssetReadOutcome (AssetRoute.kt matches it with `when`), so no caller sees the
    // number, and Hash is not derived.
    /// The path is an indexed content asset; `bytes` are its current on-disk content.
    Found { bytes: Vec<u8> },
    /// The path is an indexed content asset, but its on-disk file vanished: a 404 (the disk is the source of truth).
    IndexedButMissing,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_facade_is_object_safe_and_thread_safe() {
        fn assert_send_sync<T: ?Sized + Send + Sync>() {}
        assert_send_sync::<dyn ReadFacade>();
        let _unused: Option<Arc<dyn ReadFacade>> = None;
    }

    #[test]
    fn asset_read_outcome_found_is_equal_by_content_and_unequal_for_different_bytes() {
        let found = AssetReadOutcome::Found {
            bytes: b"body".to_vec(),
        };
        assert_eq!(
            found,
            AssetReadOutcome::Found {
                bytes: b"body".to_vec()
            }
        );
        assert_ne!(
            found,
            AssetReadOutcome::Found {
                bytes: b"bodz".to_vec()
            }
        );
        assert_ne!(found, AssetReadOutcome::IndexedButMissing);
    }
}
