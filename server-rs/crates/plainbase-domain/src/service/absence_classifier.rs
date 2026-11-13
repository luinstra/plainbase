//! Port of `server/src/main/kotlin/com/plainbase/domain/service/AbsenceClassifier.kt`.
//!
//! The tests module also holds the in-test fakes later service units share, as `login_service`'s tests share
//! `setup_service`'s: `tests::FakeContentStore` and the in-memory id map `tests::MemIdMap`.

use std::error::Error;
use std::fmt;
use std::sync::Arc;

use indexmap::IndexMap;

use crate::content::{ContentPathPolicy, ContentRead, ContentStore, StoreRead, allows_rooted_file};
use crate::page::{PageId, PageIndex};
use crate::repository::{IdMapRepository, StoreError};
use crate::root::{RootName, RootedPageId, RootedPath};
use crate::service::{RootStoreError, ServiceError};

/// **404-vs-503, in the domain, in ONE place.** Every consumer of an absent read asks this; none re-derives it, and no
/// adapter may - the local store's "indexed-only visibility" policy is this same principle implemented one layer too
/// low, against the SCAN's snapshot instead of against the durable index, and that is precisely how a page safe on an
/// unmounted disk came to answer 404.
///
/// > A read for a page the durable index HAS, whose bytes the store cannot produce, is **503**.
/// > A **404** only for a page the index does not have.
///
/// There is no `stat` here, no file key, no blank-directory check, and no `available()` - not because they are
/// expensive but because they are the WRONG KIND OF FACT. Every one of them is a probe of the filesystem, and the
/// filesystem is exactly what cannot answer the question: an empty mount point, a deliberately emptied root, a partial
/// restore and a decoy tree produce IDENTICAL observations. The `id_map` is not a probe. It is a durable record of a page
/// we bound, and it is the only party to this that KNOWS something.
///
/// A page whose binding this returns [`ContentRead::AbsenceUnknown`] for is in LIMBO (`crate::root::RootLimbo` is the
/// same set, derived per pass for reporting). It is not a deletion, and it must never become one by accident: every
/// consumer's arm ends in "come back later" rather than in "it's gone", and [`AbsenceUnverified`] is the carrier that
/// says so on the wire.
pub struct AbsenceClassifier {
    id_map: Arc<dyn IdMapRepository>,
    policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
}

impl std::fmt::Debug for AbsenceClassifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AbsenceClassifier").finish_non_exhaustive()
    }
}

impl AbsenceClassifier {
    pub fn new(
        id_map: Arc<dyn IdMapRepository>,
        policies: IndexMap<RootName, Arc<ContentPathPolicy>>,
    ) -> AbsenceClassifier {
        AbsenceClassifier { id_map, policies }
    }

    /// The ONE rule, over a store read that has already happened.
    // hazard 11: Kotlin throws the id map's failure from the `NoBytes` arm; its only main-code caller is `read`.
    pub fn classify(
        &self,
        target: &RootedPath,
        read: StoreRead,
    ) -> Result<ContentRead, StoreError> {
        if !self.allows_file(target) {
            return Ok(ContentRead::ConfirmedAbsent);
        }
        match read {
            StoreRead::Bytes(bytes) => Ok(ContentRead::Bytes(bytes)),
            StoreRead::RootDown => Ok(ContentRead::RootDown),
            StoreRead::NoBytes => self.absence_at(target),
        }
    }

    /// Read `target` from `store` and classify it - the shape almost every consumer wants.
    ///
    /// The store is read first, even for a target the policy hides, as Kotlin evaluates the read before it classifies.
    /// A store failure passes through unchanged, so an `Io` stays a root-loss candidate; an id map failure becomes
    /// `Other`.
    // hazard 11: Kotlin throws both. IndexSourceReader.kt:113 is contained by its scan catch (:43-65, the root-loss
    // classifier); AnchorPrecompute.kt:246 by the precompute catch-all (:147-164, a retry); WritePipeline.kt:424 by the
    // boot reconcile's per-page catch (:391-397); AdoptionPass.kt:423 runs under `RootLossClassifier.guarding`
    // (:405-433); IndexBuilder.kt:615 escapes `reindex` into WritePipeline's containment (:262-269);
    // GuardedMutatingFacade.kt:531 catches it as `Unreadable`. GuardedReadFacade.kt:276, GuardedDiscussionFacade.kt:343,
    // DiscussionReadProjection.kt:257, IndexProposalBaseReader.kt:48 and DiscussionModule.kt:98 let it reach the edge's
    // catch-all 500.
    pub fn read(
        &self,
        store: &dyn ContentStore,
        target: &RootedPath,
    ) -> Result<ContentRead, RootStoreError> {
        let read = store.read_classified(&target.path)?;
        self.classify(target, read)
            .map_err(|failure| RootStoreError::Other(Box::new(failure)))
    }

    /// The rule ALONE, for an absence a consumer observed some other way than through
    /// [`ContentStore::read_classified`]: a `CasResult::Deleted` (the CAS resolved no file to swap), a page missing from
    /// a published snapshot. Those are the same NO-BYTES fact arriving by a different road, and they get the same answer
    /// - which is the whole reason this is one classifier and not a rule copied into each caller.
    // hazard 11: Kotlin throws the id map's failure. WritePipeline.kt:129 sits in the CAS arm outside any catch (the edge's
    // catch-all 500), and DiscussionPageResolver.kt:39 is called from DiscussionReadProjection.kt:200, also uncaught.
    pub fn absence_at(&self, target: &RootedPath) -> Result<ContentRead, StoreError> {
        if !self.allows_file(target) {
            return Ok(ContentRead::ConfirmedAbsent);
        }
        // hazard 7: not a regex match; `find` is the id map lookup.
        Ok(if self.id_map.find(target)?.is_some() {
            ContentRead::AbsenceUnknown
        } else {
            ContentRead::ConfirmedAbsent
        })
    }

    // hazard 11: Kotlin throws the id map's failure; DiscussionPageResolver.kt:38 lets it reach the edge's catch-all
    // through DiscussionReadProjection.kt:200.
    pub fn absence_of_id(&self, root: &RootName, id: PageId) -> Result<ContentRead, StoreError> {
        let Some(binding) = self.id_map.binding_in_root(root, id)? else {
            return Ok(ContentRead::ConfirmedAbsent);
        };
        Ok(if self.allows_file(&binding.path) {
            ContentRead::AbsenceUnknown
        } else {
            ContentRead::ConfirmedAbsent
        })
    }

    /// **The gate every id-addressed surface owes, and the shape the 404 lie actually took.** A page MISSING FROM THE
    /// SNAPSHOT while the durable index still BINDS it is not a page that does not exist - it is a page the last pass
    /// could not read - and each of the three guarded facades used to resolve exactly that state into its own flavor of
    /// "gone": a 404 on a read, a `page_deleted` conflict on a write, a `StaleBase` on a propose. Three surfaces, three
    /// vocabularies, ONE wrong belief.
    ///
    /// So the belief is checked in ONE place, and it fails rather than returning an outcome: an "it's gone" answer must
    /// not be reachable from here by forgetting to look at the result. A miss whose id the index does NOT bind passes
    /// straight through - that is a genuine 404, and the caller's own not-found outcome is right.
    ///
    /// `root` is the id's OWNING root, already resolved and already availability-gated by the caller: root-down outranks
    /// absence (if the disk is gone we know nothing at all), so `RootUnavailable` fires first and this is only ever
    /// asked about a root that is UP.
    ///
    /// ROOTED: the snapshot presence check and the durable-binding check both key on `root`, not on the bare id. A page
    /// present under a DIFFERENT root than `root` is not this (`root`, id)'s presence, and a durable binding under a
    /// different root is not this root's limbo - so the pinned-write / cross-root-move window resolves 503-vs-404 by the
    /// root the caller actually gated on, never by whoever else holds the id.
    pub fn require_verified_absence(
        &self,
        root: &RootName,
        id: PageId,
        snapshot: &PageIndex,
    ) -> Result<(), ServiceError> {
        let rooted = RootedPageId {
            root: root.clone(),
            id,
        };
        if snapshot.page_at(&rooted).is_some() {
            return Ok(());
        }
        let Some(binding) = self.id_map.binding_in_root(root, id)? else {
            return Ok(());
        };
        if self.allows_file(&binding.path) {
            // hazard 11: Kotlin throws `AbsenceUnverified` (and the id map's failure, `Internal` here). No caller catches
            // either: GuardedReadFacade.kt:162, :179, :204, :307, :339, GuardedMutatingFacade.kt:187, :263, :521,
            // GuardedProposalFacade.kt:134, GuardedDiscussionFacade.kt:339 and DiscussionModule.kt:96 pass it to the edge,
            // where RouteSupport.kt:411 answers 503 `absence_unverified` and PlainbaseMcpServer.kt:350 `unverifiedResult`.
            return Err(AbsenceUnverified {
                root: root.clone(),
                subject: id.value(),
            }
            .into());
        }
        Ok(())
    }

    fn allows_file(&self, target: &RootedPath) -> bool {
        allows_rooted_file(&self.policies, target)
    }
}

/// **The bytes are not there, and we cannot prove they are gone** - the `ContentRead::AbsenceUnknown` carrier, and
/// the twin of [`RootUnavailable`](crate::service::RootUnavailable) for the case where the ROOT is perfectly healthy
/// and one PAGE is in doubt.
///
/// Mapped in the same two places `RootUnavailable` is (the `guarded {}` funnel and the MCP catch funnels) to **503
/// `absence_unverified` + `Retry-After`** - and it is a DISTINCT code, deliberately. Reporting a limbo page as
/// `root_unavailable` would be a second lie on top of the first: the disk is fine, the other pages of that root are
/// serving normally, and an operator sent to remount a healthy volume is an operator sent to fix nothing.
///
/// It also self-heals on its own, which `root_unavailable` never does: the page is witnessed again, it drops out of
/// limbo, and no code runs. Hence the SHORT retry window.
///
/// `subject` is the page id or the rooted path the caller was asking about - a message, never a decision.
// hazard 11: Kotlin throws this from AbsenceClassifier.kt:100, WritePipeline.kt:129, ProposalService.kt:104 and :306,
// AdoptionPass.kt:426, GuardedDiscussionFacade.kt:147, :185 and :250, and GuardedMutatingFacade.kt:538.
// RouteSupport.kt:411 answers 503 `absence_unverified`, PlainbaseMcpServer.kt:350 maps it to `unverifiedResult`, and
// DiscussionReads.kt:507 rethrows it.
#[derive(Debug, Clone)]
pub struct AbsenceUnverified {
    pub root: RootName,
    pub subject: String,
}

impl AbsenceUnverified {
    /// Kotlin's secondary constructor: the subject is the rooted path's tree path.
    pub fn at(target: &RootedPath) -> Self {
        Self {
            root: target.root.clone(),
            subject: target.path.value(),
        }
    }
}

impl fmt::Display for AbsenceUnverified {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "the absence of '{}' in root '{}' is UNVERIFIED: the durable index still binds it, and the store cannot \
             produce its bytes. It is neither present nor proven deleted - do not treat it as gone.",
            self.subject,
            self.root.value()
        )
    }
}

impl Error for AbsenceUnverified {}

#[cfg(test)]
pub(crate) mod tests {
    //! Besides this file's tests, two in-test fakes for the service units after this one. [`FakeContentStore`] scripts
    //! a scan and classified reads per path (bytes, a downed root, an IO failure); [`MemIdMap`] stands in for the app
    //! database's id map (the Kotlin tests run on in-memory SQLite).

    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Mutex, MutexGuard};

    use indexmap::IndexSet;

    use super::*;
    use crate::content::{
        CasResult, ContentEntry, ContentFile, ContentStat, CreateResult, ScanResult, TreePath,
        WatchCallbacks, WatchHandle,
    };
    use crate::model::IdentityIssue;
    use crate::page::{Frontmatter, IndexedPage, RootSection};
    use crate::principal::EditGrant;
    use crate::repository::{BindOutcome, ClaimantState, IdBinding, Supersession};
    use crate::root::RetiredBinding;

    /// What [`FakeContentStore`] answers for one scripted path. An unscripted path has no bytes.
    pub(crate) enum FakeRead {
        Bytes(Vec<u8>),
        RootDown,
        /// An `IOException` on a live root, as the message of the `Io` the read returns.
        Io(String),
    }

    /// A content store whose scan lists every scripted path and whose classified reads answer as scripted. Every
    /// other operation returns an `Err` (or, for the infallible `list` and `stat`, panics): a test that needs one
    /// extends this fake.
    pub(crate) struct FakeContentStore {
        files: IndexMap<TreePath, FakeRead>,
        reads: AtomicUsize,
    }

    impl FakeContentStore {
        pub(crate) fn new() -> FakeContentStore {
            FakeContentStore {
                files: IndexMap::new(),
                reads: AtomicUsize::new(0),
            }
        }

        pub(crate) fn with(mut self, path: &str, read: FakeRead) -> FakeContentStore {
            self.files.insert(TreePath::require(path).unwrap(), read);
            self
        }

        /// How many classified reads the store has served.
        pub(crate) fn reads(&self) -> usize {
            self.reads.load(Ordering::SeqCst)
        }

        fn unscripted(operation: &str) -> RootStoreError {
            RootStoreError::Other(format!("FakeContentStore does not script {operation}").into())
        }
    }

    impl ContentStore for FakeContentStore {
        /// Down when any path is scripted [`FakeRead::RootDown`].
        fn available(&self) -> Result<bool, RootStoreError> {
            Ok(!self
                .files
                .values()
                .any(|read| matches!(read, FakeRead::RootDown)))
        }

        fn scan(&self) -> Result<ScanResult, RootStoreError> {
            Ok(ScanResult {
                files: self
                    .files
                    .keys()
                    .map(|path| ContentFile {
                        path: path.clone(),
                        raw_name: path.name().to_owned(),
                    })
                    .collect(),
                folders: Vec::new(),
                issues: Vec::new(),
                complete: true,
            })
        }

        fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
            match self.read_classified(path)? {
                StoreRead::Bytes(bytes) => Ok(Some(bytes)),
                StoreRead::NoBytes | StoreRead::RootDown => Ok(None),
            }
        }

        fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            match self.files.get(path) {
                None => Ok(StoreRead::NoBytes),
                Some(FakeRead::Bytes(bytes)) => Ok(StoreRead::Bytes(bytes.clone())),
                Some(FakeRead::RootDown) => Ok(StoreRead::RootDown),
                Some(FakeRead::Io(message)) => {
                    Err(RootStoreError::Io(std::io::Error::other(message.clone())))
                }
            }
        }

        fn list(&self, _: Option<&TreePath>) -> Vec<ContentEntry> {
            panic!("FakeContentStore does not script list")
        }

        fn stat(&self, _: &TreePath) -> Option<ContentStat> {
            panic!("FakeContentStore does not script stat")
        }

        fn write(&self, _: &TreePath, _: &[u8]) -> Result<(), RootStoreError> {
            Err(Self::unscripted("write"))
        }

        fn compare_and_swap_write(
            &self,
            _: &TreePath,
            _: &str,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CasResult, RootStoreError> {
            Err(Self::unscripted("compare_and_swap_write"))
        }

        fn create_exclusive(
            &self,
            _: &TreePath,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            Err(Self::unscripted("create_exclusive"))
        }

        fn write_asset_exclusive(
            &self,
            _: &EditGrant,
            _: &TreePath,
            _: &[u8],
            _: &dyn Fn(&[u8]) -> String,
        ) -> Result<CreateResult, RootStoreError> {
            Err(Self::unscripted("write_asset_exclusive"))
        }

        fn watch(&self, _: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
            Err(Self::unscripted("watch"))
        }
    }

    /// The live bindings of an id map, held in memory. It models `find`, `binding_in_root` and a `bind` that displaces
    /// nobody; every tombstone, issue and displacement query returns an `Err`, so a test that needs one extends this
    /// fake instead of reading a silent empty answer. [`MemIdMap::failing`] fails every call, as a locked database does.
    #[derive(Default)]
    pub(crate) struct MemIdMap {
        bindings: Mutex<Vec<IdBinding>>,
        failure: Option<String>,
    }

    impl MemIdMap {
        pub(crate) fn failing(message: &str) -> MemIdMap {
            MemIdMap {
                bindings: Mutex::default(),
                failure: Some(message.to_owned()),
            }
        }

        fn check(&self) -> Result<(), StoreError> {
            match &self.failure {
                Some(message) => Err(StoreError::new(message.clone())),
                None => Ok(()),
            }
        }

        fn live(&self) -> Result<MutexGuard<'_, Vec<IdBinding>>, StoreError> {
            self.check()?;
            Ok(self.bindings.lock().unwrap())
        }

        fn not_modeled<T>(&self, what: &str) -> Result<T, StoreError> {
            self.check()?;
            Err(StoreError::new(format!("MemIdMap does not model {what}")))
        }
    }

    impl IdMapRepository for MemIdMap {
        fn find(&self, path: &RootedPath) -> Result<Option<IdBinding>, StoreError> {
            Ok(self.live()?.iter().find(|b| b.path == *path).cloned())
        }

        fn roots_holding_id(&self, _: PageId) -> Result<Vec<RootName>, StoreError> {
            self.not_modeled("roots_holding_id")
        }

        fn retired_roots_holding_id(&self, _: PageId) -> Result<Vec<RootName>, StoreError> {
            self.not_modeled("tombstones")
        }

        fn retired_at(
            &self,
            _: &RootName,
            _: PageId,
        ) -> Result<Option<RetiredBinding>, StoreError> {
            self.not_modeled("tombstones")
        }

        fn binding_in_root(
            &self,
            root: &RootName,
            id: PageId,
        ) -> Result<Option<IdBinding>, StoreError> {
            Ok(self
                .live()?
                .iter()
                .find(|b| b.path.root == *root && b.id == id)
                .cloned())
        }

        fn retired_unbound_ids(&self) -> Result<IndexSet<RootedPageId>, StoreError> {
            self.not_modeled("tombstones")
        }

        fn is_retired_unbound(&self, _: &RootedPageId) -> Result<bool, StoreError> {
            self.not_modeled("tombstones")
        }

        fn retired_bindings(&self) -> Result<Vec<RetiredBinding>, StoreError> {
            self.not_modeled("tombstones")
        }

        fn claimant_state(&self, _: PageId) -> Result<ClaimantState, StoreError> {
            self.not_modeled("claimant_state")
        }

        /// Replaces the binding at `path`. The real store's displacement and tombstones are not modeled: binding an id
        /// another path of the root already holds is an `Err`.
        fn bind(
            &self,
            path: &RootedPath,
            id: PageId,
            materialized: bool,
            _: &Supersession,
        ) -> Result<BindOutcome, StoreError> {
            let mut live = self.live()?;
            if live
                .iter()
                .any(|b| b.path.root == path.root && b.id == id && b.path != *path)
            {
                return Err(StoreError::new("MemIdMap does not model displacement"));
            }
            live.retain(|b| b.path != *path);
            live.push(IdBinding {
                path: path.clone(),
                id,
                materialized,
            });
            Ok(BindOutcome::Bound)
        }

        fn mark_materialized(&self, _: &RootedPath) -> Result<(), StoreError> {
            self.not_modeled("mark_materialized")
        }

        fn bindings(&self) -> Result<Vec<IdBinding>, StoreError> {
            self.not_modeled("bindings")
        }

        fn roots(&self) -> Result<IndexSet<RootName>, StoreError> {
            self.not_modeled("roots")
        }

        fn record(&self, _: &IdentityIssue) -> Result<(), StoreError> {
            self.not_modeled("issues")
        }

        fn issues(&self) -> Result<Vec<IdentityIssue>, StoreError> {
            self.not_modeled("issues")
        }
    }

    fn doc() -> TreePath {
        TreePath::require("doc.md").unwrap()
    }

    fn id() -> PageId {
        PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a").unwrap()
    }

    fn notes() -> RootName {
        RootName::require("notes").unwrap()
    }

    fn rooted(root: RootName, path: TreePath) -> RootedPath {
        RootedPath { root, path }
    }

    /// AbsenceClassifierTest's `bound`: `doc.md` in the primary root.
    fn bound() -> RootedPath {
        rooted(RootName::PRIMARY, doc())
    }

    /// IndexHarness.kt:226 `allowAllPolicies`: the primary root under the shared allow-all policy.
    fn allow_all() -> IndexMap<RootName, Arc<ContentPathPolicy>> {
        IndexMap::from([(RootName::PRIMARY, ContentPathPolicy::all())])
    }

    fn hidden() -> IndexMap<RootName, Arc<ContentPathPolicy>> {
        IndexMap::from([(
            RootName::PRIMARY,
            Arc::new(ContentPathPolicy::create(|_| false, |_| false, |_| false)),
        )])
    }

    /// ContentPolicyTestConstructors.kt:9-10: a classifier over `allowAllPolicies()`.
    fn classifier(id_map: &Arc<MemIdMap>) -> AbsenceClassifier {
        AbsenceClassifier::new(id_map.clone(), allow_all())
    }

    fn bind(id_map: &MemIdMap, target: &RootedPath, materialized: bool) {
        id_map
            .bind(target, id(), materialized, &Supersession::none())
            .unwrap();
    }

    fn snapshot_with(root: &RootName, path: &str) -> PageIndex {
        let page = Arc::new(IndexedPage {
            id: id(),
            root: root.clone(),
            path: TreePath::require(path).unwrap(),
            slug: "doc".to_owned(),
            url_path: None,
            title: "Doc".to_owned(),
            frontmatter: Frontmatter::empty(),
            materialized: false,
            markdown: String::new(),
            content_hash: "h".to_owned(),
            commit: None,
            html: String::new(),
            headings: Vec::new(),
            links: Vec::new(),
            sections: Vec::new(),
        });
        PageIndex::new(vec![RootSection {
            root: root.clone(),
            pages: vec![page],
            folders: Vec::new(),
            assets: IndexSet::new(),
        }])
        .unwrap()
    }

    fn unverified(result: Result<(), ServiceError>) -> AbsenceUnverified {
        match result {
            Err(ServiceError::AbsenceUnverified(absence)) => absence,
            other => panic!("expected AbsenceUnverified, got {other:?}"),
        }
    }

    // ---- the rule itself, in the one place it exists (AbsenceClassifierTest.kt) ----

    #[test]
    fn the_classifier_decides_on_the_index_and_on_nothing_else_bound_absence_unknown_unbound_confirmed_absent()
     {
        let id_map = Arc::new(MemIdMap::default());
        let absence = classifier(&id_map);

        // no bytes, and the index has never heard of this page: nothing is in doubt - the honest 404
        assert_eq!(
            absence.classify(&bound(), StoreRead::NoBytes).unwrap(),
            ContentRead::ConfirmedAbsent
        );

        bind(&id_map, &bound(), false);

        // the SAME observation, and now the index binds it: 503. The store's answer did not change - ours did
        assert_eq!(
            absence.classify(&bound(), StoreRead::NoBytes).unwrap(),
            ContentRead::AbsenceUnknown
        );
        assert_eq!(
            absence.absence_at(&bound()).unwrap(),
            ContentRead::AbsenceUnknown
        );
        // a downed root outranks both - nothing may be concluded about a tree we cannot look at
        assert_eq!(
            absence.classify(&bound(), StoreRead::RootDown).unwrap(),
            ContentRead::RootDown
        );
        // and bytes are bytes
        assert_eq!(
            absence
                .classify(&bound(), StoreRead::Bytes(b"x".to_vec()))
                .unwrap(),
            ContentRead::Bytes(b"x".to_vec())
        );
    }

    #[test]
    fn a_hidden_durable_target_is_absent_even_when_a_stale_store_can_still_return_its_bytes() {
        let id_map = Arc::new(MemIdMap::default());
        bind(&id_map, &bound(), true);
        let absence = AbsenceClassifier::new(id_map, hidden());

        assert_eq!(
            absence
                .classify(&bound(), StoreRead::Bytes(b"secret".to_vec()))
                .unwrap(),
            ContentRead::ConfirmedAbsent
        );
        assert_eq!(
            absence.classify(&bound(), StoreRead::NoBytes).unwrap(),
            ContentRead::ConfirmedAbsent
        );
    }

    // ---- Rust-only: every Err path and the read order ----

    // Not in the Kotlin suite. AbsenceClassifier.kt:43-55 over every scripted read the fake's scan lists.
    #[test]
    fn read_classifies_each_scanned_file_and_passes_a_store_io_failure_through_as_io() {
        let id_map = Arc::new(MemIdMap::default());
        bind(
            &id_map,
            &rooted(RootName::PRIMARY, TreePath::require("bound.md").unwrap()),
            false,
        );
        let store = FakeContentStore::new()
            .with("page.md", FakeRead::Bytes(b"# Page\n".to_vec()))
            .with("down.md", FakeRead::RootDown)
            .with("eio.md", FakeRead::Io("EIO".to_owned()));
        assert!(!store.available().unwrap());
        let absence = classifier(&id_map);

        let scanned: Vec<TreePath> = store
            .scan()
            .unwrap()
            .files
            .into_iter()
            .map(|file| file.path)
            .collect();
        assert_eq!(
            scanned.iter().map(TreePath::value).collect::<Vec<_>>(),
            ["page.md", "down.md", "eio.md"]
        );
        let read = |path: &TreePath| absence.read(&store, &rooted(RootName::PRIMARY, path.clone()));
        assert_eq!(
            read(&scanned[0]).unwrap(),
            ContentRead::Bytes(b"# Page\n".to_vec())
        );
        assert_eq!(read(&scanned[1]).unwrap(), ContentRead::RootDown);
        match read(&scanned[2]) {
            Err(RootStoreError::Io(cause)) => assert_eq!(cause.to_string(), "EIO"),
            other => panic!("expected Io, got {other:?}"),
        }
        // An unscripted path has no bytes: bound is limbo, unbound the honest 404.
        assert_eq!(
            read(&TreePath::require("bound.md").unwrap()).unwrap(),
            ContentRead::AbsenceUnknown
        );
        assert_eq!(
            read(&TreePath::require("gone.md").unwrap()).unwrap(),
            ContentRead::ConfirmedAbsent
        );
        assert_eq!(store.reads(), 5);
        assert!(FakeContentStore::new().available().unwrap());
    }

    // Not in the Kotlin suite. AbsenceClassifier.kt:55: an id map failure under `read` is `Other` with its text kept,
    // not `Io`, so the root-loss classifier never re-probes a database failure.
    #[test]
    fn read_turns_an_id_map_failure_into_other() {
        let absence = AbsenceClassifier::new(
            Arc::new(MemIdMap::failing("database is locked")),
            allow_all(),
        );
        let store = FakeContentStore::new();
        match absence.read(&store, &bound()) {
            Err(RootStoreError::Other(cause)) => {
                assert_eq!(cause.to_string(), "database is locked")
            }
            other => panic!("expected Other, got {other:?}"),
        }
        assert_eq!(store.reads(), 1);
    }

    // Not in the Kotlin suite. AbsenceClassifier.kt:55 reads before it classifies, so a hidden target still costs one
    // store read (and its root-loss probe), and its IO failure still escapes; the id map is never asked.
    #[test]
    fn read_asks_the_store_first_even_for_a_hidden_target() {
        let absence = AbsenceClassifier::new(Arc::new(MemIdMap::failing("unreachable")), hidden());
        let store = FakeContentStore::new()
            .with("doc.md", FakeRead::Bytes(b"secret".to_vec()))
            .with("eio.md", FakeRead::Io("EIO".to_owned()));
        assert_eq!(
            absence.read(&store, &bound()).unwrap(),
            ContentRead::ConfirmedAbsent
        );
        let eio = rooted(RootName::PRIMARY, TreePath::require("eio.md").unwrap());
        assert!(matches!(
            absence.read(&store, &eio),
            Err(RootStoreError::Io(_))
        ));
        assert_eq!(store.reads(), 2);
    }

    // Not in the Kotlin suite. AbsenceClassifier.kt:63-70: a hidden target never consults the id map, and a visible one
    // carries the id map's failure out.
    #[test]
    fn absence_at_skips_the_id_map_for_a_hidden_target_and_otherwise_returns_its_failure() {
        let failing = Arc::new(MemIdMap::failing("database is locked"));
        let hidden_absence = AbsenceClassifier::new(failing.clone(), hidden());
        assert_eq!(
            hidden_absence.absence_at(&bound()).unwrap(),
            ContentRead::ConfirmedAbsent
        );
        assert_eq!(
            AbsenceClassifier::new(failing, allow_all())
                .absence_at(&bound())
                .unwrap_err()
                .to_string(),
            "database is locked"
        );
    }

    // Not in the Kotlin suite. AbsenceClassifier.kt:72-75.
    #[test]
    fn absence_of_id_is_limbo_only_for_a_visible_binding_in_that_root() {
        let id_map = Arc::new(MemIdMap::default());
        let absence = classifier(&id_map);
        assert_eq!(
            absence.absence_of_id(&RootName::PRIMARY, id()).unwrap(),
            ContentRead::ConfirmedAbsent
        );
        bind(&id_map, &bound(), false);
        assert_eq!(
            absence.absence_of_id(&RootName::PRIMARY, id()).unwrap(),
            ContentRead::AbsenceUnknown
        );
        assert_eq!(
            absence.absence_of_id(&notes(), id()).unwrap(),
            ContentRead::ConfirmedAbsent
        );
        assert_eq!(
            AbsenceClassifier::new(id_map, hidden())
                .absence_of_id(&RootName::PRIMARY, id())
                .unwrap(),
            ContentRead::ConfirmedAbsent
        );
        assert_eq!(
            AbsenceClassifier::new(Arc::new(MemIdMap::failing("disk I/O error")), allow_all())
                .absence_of_id(&RootName::PRIMARY, id())
                .unwrap_err()
                .to_string(),
            "disk I/O error"
        );
    }

    // Not in the Kotlin suite. AbsenceClassifier.kt:97-101: a bound, visible id missing from the snapshot is
    // `AbsenceUnverified` naming the root and the bare id; a page the snapshot holds passes before the id map is asked.
    #[test]
    fn require_verified_absence_refuses_a_bound_page_the_snapshot_lacks() {
        let id_map = Arc::new(MemIdMap::default());
        let absence = classifier(&id_map);
        let empty = PageIndex::empty();
        assert!(
            absence
                .require_verified_absence(&RootName::PRIMARY, id(), &empty)
                .is_ok()
        );

        bind(&id_map, &bound(), false);
        let refused =
            unverified(absence.require_verified_absence(&RootName::PRIMARY, id(), &empty));
        assert_eq!(refused.root, RootName::PRIMARY);
        assert_eq!(refused.subject, "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a");

        let present = snapshot_with(&RootName::PRIMARY, "moved.md");
        assert!(
            absence
                .require_verified_absence(&RootName::PRIMARY, id(), &present)
                .is_ok()
        );
        let failing =
            AbsenceClassifier::new(Arc::new(MemIdMap::failing("unreachable")), allow_all());
        assert!(
            failing
                .require_verified_absence(&RootName::PRIMARY, id(), &present)
                .is_ok()
        );
        assert!(
            AbsenceClassifier::new(id_map, hidden())
                .require_verified_absence(&RootName::PRIMARY, id(), &empty)
                .is_ok()
        );
    }

    // Not in the Kotlin suite. AbsenceClassifier.kt:92-100: both checks key on the gated root. A page present under
    // another root does not satisfy this root, and a binding under another root is not this root's limbo.
    #[test]
    fn require_verified_absence_is_rooted() {
        let id_map = Arc::new(MemIdMap::default());
        let absence = AbsenceClassifier::new(
            id_map.clone(),
            IndexMap::from([
                (RootName::PRIMARY, ContentPathPolicy::all()),
                (notes(), ContentPathPolicy::all()),
            ]),
        );
        bind(&id_map, &rooted(notes(), doc()), false);
        let elsewhere = snapshot_with(&RootName::PRIMARY, "doc.md");
        let refused = unverified(absence.require_verified_absence(&notes(), id(), &elsewhere));
        assert_eq!(refused.root, notes());
        assert!(
            absence
                .require_verified_absence(&RootName::PRIMARY, id(), &PageIndex::empty())
                .is_ok()
        );
    }

    // Not in the Kotlin suite. AbsenceClassifier.kt:99: the id map's failure is `Internal`, with its text kept.
    #[test]
    fn require_verified_absence_carries_an_id_map_failure_as_internal() {
        let absence = AbsenceClassifier::new(
            Arc::new(MemIdMap::failing("database is locked")),
            allow_all(),
        );
        match absence.require_verified_absence(&RootName::PRIMARY, id(), &PageIndex::empty()) {
            Err(ServiceError::Internal(cause)) => {
                assert_eq!(cause.to_string(), "database is locked")
            }
            other => panic!("expected Internal, got {other:?}"),
        }
    }

    // Not in the Kotlin suite. Expected text from the AbsenceClassifier.kt:121-122 template.
    #[test]
    fn the_message_names_the_subject_and_the_root() {
        let by_id = AbsenceUnverified {
            root: RootName::PRIMARY,
            subject: "0197b1c0-5e2a-7b34-9c1d-2f6a8e4b7d01".to_owned(),
        };
        assert_eq!(
            by_id.to_string(),
            "the absence of '0197b1c0-5e2a-7b34-9c1d-2f6a8e4b7d01' in root 'docs' is UNVERIFIED: the durable index \
             still binds it, and the store cannot produce its bytes. It is neither present nor proven deleted - do \
             not treat it as gone."
        );
    }

    // Not in the Kotlin suite.
    #[test]
    fn a_rooted_path_gives_its_root_and_its_tree_path() {
        let target = RootedPath {
            root: RootName::require("notes").unwrap(),
            path: TreePath::require("guide/intro.md").unwrap(),
        };
        let absence = AbsenceUnverified::at(&target);
        assert_eq!(absence.root, target.root);
        assert_eq!(absence.subject, "guide/intro.md");
    }
}
