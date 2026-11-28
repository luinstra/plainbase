//! Port of `server/src/main/kotlin/com/plainbase/domain/root/ObservationEpoch.kt`.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, PoisonError, RwLock};

use arc_swap::ArcSwap;
use indexmap::IndexSet;

use crate::content::TreePath;
use crate::repository::{RetirementRepository, StoreError};
use crate::root::{BindingRef, ObservationId, RootConvergence, RootName};
use crate::service::PassStamps;

/// **The event never carries authority. The unbroken OBSERVATION does, and the scan confirms.**
///
/// EPOCH confirmation lets the absence pass converge online deletes. Without a proof source nothing can be
/// reaped; this source confirms exactly the deletes an unbroken observation can prove.
///
/// **Why not trust the delete EVENT?** Because an unmount, a rename-flip's `rm -rf site.old` landing on
/// inode-tracked watches, and a watcher fault all produce delete events - and on macOS the JDK `WatchService` is a
/// POLLER, so a "delete event" there is literally a scan-diff, which makes per-event proof circular. The event is
/// only ever a reason to LOOK; what decides is whether the tree we are looking at is one we have been watching
/// WITHOUT A GAP since we last read the page.
///
/// ```text
/// CLOSED --[establish(), at the TOP of a pass, under WHOLE coverage]--> OPEN
///         mint a NEW ObservationId over an EMPTY witness; earn NO CONFIRMATION - it has nothing to compare against, and
///         RETROACTIVE authority IS the decoy hole. The pass's own scan then folds its pages into the witness, so an
///         opening pass still proves exactly nothing. The open happens HERE, before any evidence is read, so that its
///         revoke can never be mistaken for a mid-pass break by a stamp taken later (revoke-before-stamp).
///
/// OPEN --[a COMPLETE scan, epoch UNBROKEN]--> OPEN                  (a CONFIRMATION scan)
///         KEEP the id. Confirm every binding the epoch WITNESSED that this scan did NOT see; then fold the newly-seen
///         pages into the witness set. *** This is what lets the pass converge an online delete. ***
///
/// OPEN --[any BREAK]--> CLOSED
///         revoke the ObservationId, which invalidates every outstanding proof by the freshness rule. The pass the
///         break landed in mints NOTHING further for this root; the NEXT pass's establish() opens a FRESH epoch, whose
///         witness is gathered AFTER the break - with NO authority over anything it did not then witness.
/// ```
///
/// **The asymmetry is load-bearing: an OPENING scan proves nothing; only a CONFIRMATION scan can.** An epoch must
/// have SEEN a page before it may say the page is gone. That one rule is what stops a re-registration on a bare
/// mountpoint from reaping a corpus it never saw, and it is why [`Open::witnessed`] is a set rather than a flag.
///
/// **Scoping, equally load-bearing:** an epoch's proofs cover ONLY the pages in its witness set. A durable row
/// absent from the base scan stays in LIMBO ([`RootLimbo`](crate::root::RootLimbo)) no matter how healthy the epoch is.
///
/// **The DURABLE token is the truth; this holder is a cache that is only valid while it still holds it.** A break
/// arrives on a watcher thread and revokes the root's [`ObservationId`] in the app DB; this map is then updated
/// best-effort. So every read of an epoch re-checks its token against `root_observation` (`live_epoch`) rather than
/// trusting the map, which means a break that raced a pass cannot leave a live-looking epoch behind: the token has
/// moved, so the epoch is dead, whatever the map says. That is the same argument the proof-apply transaction rests
/// on, applied one layer earlier.
///
/// **What that argument does NOT cover, and what does.** The stores here are plain `load() + store()`, not compare-and-set,
/// so a racing store CAN lose a write - including a blinding break's [`Epoch::Unobserved`]. The token argument does not save
/// that case, because a subsequent open mints a fresh token and the map would then look consistent. What actually closes
/// it lives two files away: every blinding cause also marks the root UNAVAILABLE and stays that way for the process
/// (`WATCHER_FAILED` from the watcher's `onFailure`, `ROOT_LOST` via the loss classifier), and an unavailable root is
/// never scanned again - so a wrongly-reopened epoch opens over an empty witness, never gets its confirmation scan, and
/// proves nothing. Naming that belt here on purpose: the lock-free holder is only safe WITH it.
pub struct ObservationEpoch {
    retirements: Arc<dyn RetirementRepository>,
    /// Watch coverage, read (never written) here: an epoch may not OPEN on a tree whose watcher cannot see all of it.
    convergence: Arc<RootConvergence>,
    // Shutdown is permanent for this run, even if a racing watcher replaces a holder snapshot.
    stopped: RwLock<HashSet<RootName>>,
    // Kotlin `AtomicReference<Map<RootName, Epoch>>` with plain `load` and `store`: each is atomic and a load
    // sees every store that completed before it, but `store(load() + pair)` is two operations, so a racing store can
    // lose a write. That is deliberate and the type KDoc names what makes it safe (the token re-check in `live_epoch`
    // and the availability belt). Separate loads and stores keep that window open on purpose: `live_epoch` reads the
    // `Open` entry before it asks the repository for the token, and `confirm_from_scan` stores that same entry back, so
    // a break landing between the two is overwritten. A compare-and-set retry would rebuild the same `Open` from a
    // read taken before `retirements.observation`, so closing the race would mean redoing the repository call
    // inside the retry.
    // There is no compare-and-set, so no snapshot is ever compared by identity.
    // Kotlin `Map + pair` keeps insertion order, but the map is private and only looked up, never iterated,
    // so a HashMap loses nothing observable.
    holder: ArcSwap<HashMap<RootName, Epoch>>,
}

impl std::fmt::Debug for ObservationEpoch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ObservationEpoch").finish_non_exhaustive()
    }
}

/// The epoch's continuity token and the non-empty bindings its confirmation scan proved gone.
// Kotlin's constructor is public. Here the fields are private and the only constructor is private to this module,
// called only by `confirm_from_scan`, so no code can forge the observation id an EPOCH proof will be stamped with.
// `Clone` copies the same values, so it forges nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpochConfirmation {
    observation_id: ObservationId,
    // Filled in `durable` order, which becomes the EPOCH proof's covers; IndexSet equality ignores order, as
    // Kotlin's does.
    gone: IndexSet<BindingRef>,
}

impl EpochConfirmation {
    fn new(observation_id: ObservationId, gone: IndexSet<BindingRef>) -> Option<Self> {
        if gone.is_empty() {
            return None;
        }
        Some(Self {
            observation_id,
            gone,
        })
    }

    pub fn observation_id(&self) -> ObservationId {
        self.observation_id
    }

    /// Never empty.
    pub fn gone(&self) -> &IndexSet<BindingRef> {
        &self.gone
    }
}

/// One root's observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Epoch {
    /// **Nobody is watching.** No epoch can be earned here at all, and this is the state a root starts in - so
    /// the authority is opt-IN, from the ONE place that can honestly grant it ([`ObservationEpoch::observing`], called
    /// where the watcher is installed). Without this, a pass that scans a root nothing is watching would happily
    /// "confirm" a delete: two scans with an `rm` between them look exactly like two scans with an unmounted submount
    /// between them, and it is the WATCHER - not the scan - that tells those apart.
    ///
    /// A watcher that DIES returns the root here rather than merely closing its epoch. Any future
    /// availability recovery must restore READS ONLY; it is not an epoch and mints no
    /// absence authority. The precondition for recovery is described at
    /// [`RootAvailability::mark_unavailable`](crate::root::RootAvailability::mark_unavailable): the reaper's standing
    /// check leans on marks being sticky, so availability transitions must become DURABLE before any of them can be
    /// cleared.
    Unobserved,

    /// Watched, but with no unbroken observation to stand on: nothing this root fails to show us is evidence yet.
    Closed,

    Open(Open),
}

/// An unbroken observation since `observation_id` was minted, having WITNESSED exactly `witnessed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Open {
    pub observation_id: ObservationId,
    // Only probed for membership and unioned during scan confirmation, so a HashSet loses nothing.
    // Shared behind an `Arc`, so a store's copy of the map shares every root's witness set as Kotlin's copy shares
    // its immutable sets. Folding a scan in copies the one set it extends, as Kotlin's `+` does.
    pub witnessed: Arc<HashSet<TreePath>>,
}

impl ObservationEpoch {
    pub fn new(
        retirements: Arc<dyn RetirementRepository>,
        convergence: Arc<RootConvergence>,
    ) -> Self {
        ObservationEpoch {
            retirements,
            convergence,
            stopped: RwLock::default(),
            holder: ArcSwap::from_pointee(HashMap::new()),
        }
    }

    /// Whether `root` currently holds an unbroken observation (health/reporting; the proofs come from
    /// [`scanned`](Self::scanned)).
    // Kotlin throws from `retirements.observation`. No production code calls this; tests do.
    pub fn is_open(&self, root: &RootName) -> Result<bool, StoreError> {
        let stopped = self.stopped.read().unwrap_or_else(PoisonError::into_inner);
        if stopped.contains(root) {
            return Ok(false);
        }
        Ok(self.live_epoch(root)?.is_some())
    }

    /// Withdraws this watcher's absence authority before waiting for it to stop.
    pub fn stop_observing(&self, root: &RootName) -> Result<(), StoreError> {
        let mut stopped = self.stopped.write().unwrap_or_else(PoisonError::into_inner);
        stopped.insert(root.clone());
        self.store(self.load_plus(root, Epoch::Unobserved));
        self.retirements.revoke(root)?;
        Ok(())
    }

    /// **`root` is now under continuous, break-reporting observation** - called from the one place that can say so:
    /// where its watcher is installed. It grants only the RIGHT TO EARN an epoch, never an epoch: the next complete
    /// scan opens one, and that scan still proves nothing.
    // A `revoke` failure occurs after the map already says Closed, as in the JVM server. The production caller
    // runs inside server construction: resources close and the server does not start.
    pub fn observing(&self, root: &RootName) -> Result<(), StoreError> {
        self.store(self.load_plus(root, Epoch::Closed));
        // whatever a previous watcher's epoch could say, this one has not seen it
        self.retirements.revoke(root)?;
        Ok(())
    }

    /// **Bring `root`'s epoch to the state this pass will reason from, BEFORE the pass reads any evidence**:
    /// revoke-before-stamp applies to the observation token too.
    ///
    /// An epoch OPEN mints nothing, so the only durable thing it does is REVOKE - and a revoke landing mid-pass is
    /// indistinguishable, at the freshness compare, from a watcher BREAK landing mid-pass. That is what let a break
    /// arriving in the (evidence -> mint) window be swallowed: the inferred sources had to read the token late, AFTER
    /// the epoch open they must not be killed by, so they stamped the POST-break value and matched the reap they exist
    /// to forbid. Doing the open HERE, above the scan and the head bracket, leaves the token STILL for the rest of the
    /// pass - so any later movement is a break by construction, and every stamp taken after this fails closed against it.
    ///
    /// Opening over an EMPTY witness set is not a weakening: [`scanned`](Self::scanned) folds the scan's pages in on this
    /// same pass, and an epoch may only ever speak about pages it has witnessed - so an opening pass proves exactly
    /// nothing either way.
    ///
    /// **RETURNS the token this root is now observing under**, or `None` when it has no epoch (unwatched, or coverage is
    /// partial). Returning it is what closes the last hand's-breadth of the same window: an open REVOKES, so a caller
    /// that re-READ the token afterwards would pick up a break that landed in between and stamp its proofs with the very
    /// value the apply-time compare will see - swallowing it. The value handed back here is the one this pass installed,
    /// so a break after it moves the durable token PAST the stamp and the proof fails closed.
    // The rebuild calls this before gathering evidence and propagates `observation` or `revoke` failures.
    // The scheduler logs `scheduled rebuild failed`; the write pipeline reports a create as written but
    // unindexed, and the mutating facade does the same for assets.
    pub fn establish(&self, root: &RootName) -> Result<Option<ObservationId>, StoreError> {
        let stopped = self.stopped.read().unwrap_or_else(PoisonError::into_inner);
        if stopped.contains(root) || self.is_unobserved(root) {
            return Ok(None); // nobody is watching: there is no epoch to be earned here
        }
        if !self.convergence.is_whole(root) {
            // Coverage that STAYS partial reports nothing further, so this is the REOPEN guard - and the belt for a
            // live epoch that somehow outlived the transition the watcher reported.
            if self.live_epoch(root)?.is_some() {
                self.broke(root, BreakCause::CoverageLost)?;
            }
            return Ok(None);
        }
        // ONE `live_epoch` read decides and answers: re-reading to report the token would be the same gap again, smaller.
        match self.live_epoch(root)? {
            Some(epoch) => Ok(Some(epoch.observation_id)),
            None => self.open(root, HashSet::new()).map(Some),
        }
    }

    /// A BREAK: the observation now has a HOLE in it, so everything it could say about absence is worthless.
    ///
    /// The revoke is what actually does the work - it invalidates every outstanding proof by the freshness rule,
    /// including one a pass minted moments ago and has not yet applied - and the map update merely stops the next
    /// pass from having to discover the same thing. Both are safe to run twice.
    ///
    /// A [`BreakCause::blinding`] one goes further and takes the root back to [`Epoch::Unobserved`]: a dead watcher and
    /// a lost root do not leave a tree we are merely out of date about, they leave a tree nobody is watching, and the
    /// next complete scan of it must not be allowed to open an epoch on the strength of a watcher that is gone.
    // A `revoke` failure leaves both the map and durable token unchanged, so a live epoch stays live, as in the JVM
    // server. The watcher's `onBreak` handler logs OVERFLOW failures per event as `watch event handling failed`.
    // A poll-loop break failure kills the worker, whose failure handler then raises WATCHER_DIED. If that revoke
    // also fails, it escapes before `onFailure`, so the root never gets the WATCHER_FAILED availability mark.
    // Construction failures propagate to server startup. BootRootSignals records and propagates failures from
    // queued boot breaks. A rebuild's SCAN_FAILED break propagates to the handlers described on `establish`.
    pub fn broke(&self, root: &RootName, cause: BreakCause) -> Result<(), StoreError> {
        let revoked = self.retirements.revoke(root)?;
        // A break never PROMOTES. Landing on a root with no entry at all (reachable: `broke(SCAN_FAILED)` fires for
        // every local root without a complete scan, watched or not) must leave it Unobserved rather than write Closed -
        // Closed means "watched, entitled to earn an epoch", and no break is evidence that a watcher exists.
        let unobserved = self.is_unobserved(root);
        let next = if cause.blinding() || unobserved {
            Epoch::Unobserved
        } else {
            Epoch::Closed
        };
        self.store(self.load_plus(root, next));
        tracing::warn!(
            "the observation epoch for root '{root}' BROKE ({}): it can no longer prove any page gone. Its rows stay in \
             limbo until a fresh epoch witnesses them (observation {})",
            cause.name(),
            revoked.value()
        );
        Ok(())
    }

    /// One root's COMPLETE scan, `witnessed` being the pages it read. Returns the `EPOCH` confirmation it earned,
    /// which is `None` on the opening scan of an epoch - by construction, not by omission.
    ///
    /// `durable` is the root's id_map rows as they stood BEFORE this pass touched them. The returned confirmation names
    /// the durable bindings this uninterrupted epoch can declare gone. A row whose path this epoch never witnessed is
    /// not included however long the epoch has been open (the scoping rule).
    ///
    /// `unread` is the third answer, and leaving it out was a corpus bug. A scan is a WALK followed by a READ of each
    /// thing it walked, and COMPLETENESS is a property of the WALK - so a page that lost a race between the two is
    /// dropped from `witnessed` by a scan that still, correctly, saw the whole tree. This function's whole job is to
    /// turn "in the epoch, not in the witness" into "gone", so without `unread` a page we merely FAILED TO READ is
    /// reaped: tombstoned, its checkpoint deleted, and its `dirty_page` row - an interrupted save's ONLY recovery
    /// record - destroyed with it. That is `AbsenceUnknown` laundered into a fact through the read instead of the
    /// walk, and it is the exact thing the classifier says must never happen (`AbsenceClassifier`).
    ///
    /// **Witnessed, absent, and UNREAD are three answers, not two.** The third one goes to limbo, and it self-heals.
    // `_stamps` is the absence pass's captured-stamps capability, and it is only that: the fold widens this epoch's
    // future EPOCH authority, so only the pass, which alone holds a `PassStamps`, may call it. The JVM server
    // enforced this by convention with a single caller in IndexBuilder.
    // `durable` is an IndexSet because the confirmation's `gone` is filtered from it in order. `witnessed`
    // is probed for membership and unioned into the witness set, `unread` only probed, so HashSets lose nothing.
    // An `observation` failure, or a `revoke` failure on coverage loss, propagates through the rebuild
    // to the handlers described on `establish`.
    pub fn scanned(
        &self,
        _stamps: &PassStamps,
        root: &RootName,
        witnessed: &HashSet<TreePath>,
        unread: &HashSet<TreePath>,
        durable: &IndexSet<BindingRef>,
    ) -> Result<Option<EpochConfirmation>, StoreError> {
        let stopped = self.stopped.read().unwrap_or_else(PoisonError::into_inner);
        if stopped.contains(root) {
            return Ok(None);
        }
        let unobserved = self.is_unobserved(root);
        let epoch = self.live_epoch(root)?;
        if unobserved {
            return Ok(None);
        }
        if !self.convergence.is_whole(root) {
            // A tree with an unwatched subtree in it is a sample, not an observation.
            if epoch.is_some() {
                self.broke(root, BreakCause::CoverageLost)?;
            }
            return Ok(None);
        }
        Ok(epoch.and_then(|epoch| self.confirm_from_scan(root, witnessed, unread, durable, epoch)))
    }

    fn confirm_from_scan(
        &self,
        root: &RootName,
        witnessed: &HashSet<TreePath>,
        unread: &HashSet<TreePath>,
        durable: &IndexSet<BindingRef>,
        epoch: Open,
    ) -> Option<EpochConfirmation> {
        // Kotlin `filterTo(mutableSetOf())` fills a LinkedHashSet in `durable` order; the IndexSet keeps it.
        let gone: IndexSet<BindingRef> = durable
            .iter()
            .filter(|binding| {
                epoch.witnessed.contains(&binding.path)
                    && !witnessed.contains(&binding.path)
                    && !unread.contains(&binding.path)
            })
            .cloned()
            .collect();
        let Open {
            observation_id,
            witnessed: mut folded,
        } = epoch;
        Arc::make_mut(&mut folded).extend(witnessed.iter().cloned());
        self.store(self.load_plus(
            root,
            Epoch::Open(Open {
                observation_id,
                witnessed: folded,
            }),
        ));
        let confirmation = EpochConfirmation::new(observation_id, gone)?;
        tracing::info!(
            "the observation epoch for root '{root}' witnessed {} page(s) that this scan does not see: it has watched \
             this tree without a gap since it read them, so they are DELETED - {}",
            confirmation.gone().len(),
            confirmation
                .gone()
                .iter()
                .map(|binding| binding.path.value())
                .collect::<Vec<_>>()
                .join(", ")
        );
        Some(confirmation)
    }

    /// Opens a fresh epoch over `witnessed`, and mints NOTHING. The new [`ObservationId`] is what makes the break that
    /// closed the last one final: a proof minted under the old token cannot be cashed against the new one.
    ///
    /// Called only from [`establish`](Self::establish), i.e. before its pass reads any evidence, so the revoke here can
    /// never be mistaken for a mid-pass break by a stamp taken later.
    fn open(
        &self,
        root: &RootName,
        witnessed: HashSet<TreePath>,
    ) -> Result<ObservationId, StoreError> {
        let observation_id = self.retirements.revoke(root)?;
        let count = witnessed.len();
        self.store(self.load_plus(
            root,
            Epoch::Open(Open {
                observation_id,
                witnessed: Arc::new(witnessed),
            }),
        ));
        tracing::info!(
            "opened an observation epoch for root '{root}' (observation {}) over the {count} page(s) it has witnessed so \
             far. It proves NOTHING yet: an epoch must witness a page before it may say the page is gone",
            observation_id.value()
        );
        Ok(observation_id)
    }

    /// `root`'s epoch, or `None` when there is none TO TRUST - which is not the same question as "what does the map
    /// say". A break revokes the durable token from another thread and updates the map afterwards, so an epoch
    /// whose token has moved on is already dead however the map races: the token, not this holder, is the fact.
    fn live_epoch(&self, root: &RootName) -> Result<Option<Open>, StoreError> {
        // Kotlin asks the repository only when the map holds an Open epoch (`as? Epoch.Open` short-circuits).
        let Some(Epoch::Open(open)) = self.load().get(root).cloned() else {
            return Ok(None);
        };
        Ok((self.retirements.observation(root)? == open.observation_id).then_some(open))
    }

    /// Kotlin `(holder.load()[root] ?: Epoch.Unobserved) == Epoch.Unobserved`.
    // `Unobserved` is a Kotlin `data object`, whose `==` is a type test, as `matches!` is here.
    fn is_unobserved(&self, root: &RootName) -> bool {
        matches!(self.load().get(root), None | Some(Epoch::Unobserved))
    }

    /// Kotlin `holder.load()`: the published map, whole.
    fn load(&self) -> Arc<HashMap<RootName, Epoch>> {
        self.holder.load_full()
    }

    /// Kotlin `holder.load() + (root to epoch)`: a fresh load, copied with one entry replaced, not yet published.
    fn load_plus(&self, root: &RootName, epoch: Epoch) -> HashMap<RootName, Epoch> {
        let mut next = HashMap::clone(&self.load());
        next.insert(root.clone(), epoch);
        next
    }

    /// Kotlin `holder.store(next)`: publishes `next`, whatever was published since it was loaded.
    fn store(&self, next: HashMap<RootName, Epoch>) {
        self.holder.store(Arc::new(next));
    }
}

/// A hole in an observation - the ONE thing a watcher reports besides the change itself (`ContentStore.watch`'s
/// `onBreak`), and the reason its `onChange` stays deliberately uninterpreted: an event kind is not evidence, and a
/// seam built to carry paths must not be talked into carrying authority.
///
/// Every one of these revokes WHOLESALE. There is no partial break, because a gap in an observation is not scoped
/// to the paths we happen to have noticed it on - that is the whole point of it being a gap.
// Declared in the Kotlin constant order, so a later `Ord` derive would match Kotlin's ordinal order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BreakCause {
    /// The event queue overflowed: the JDK dropped an unknown set of events, so the observation has an unknown hole.
    Overflow,

    /// A subtree stopped being watchable (the inotify watch limit, a `chmod 000` directory): its edits raise NO event.
    CoverageLost,

    /// A watch key died while its directory is still THERE - a rename-flip, a remount, an unmounted submount. An
    /// ordinary `rm -rf subdir` cancels its key too, but it delivers every child's delete FIRST and leaves no
    /// directory behind, so it is observed rather than a gap.
    WatchKeyCancelled,

    /// The tree at the root's path was REPLACED (a deploy rename-in, a fresh clone): everything witnessed was witnessed
    /// against the OLD inodes, and inodes are what the watches are tracking.
    IdentityRebind,

    /// The root itself went away. Whatever happened under it while it was gone, we did not see it - and we stop watching.
    RootLost,

    /// The watch worker died: this tree stops converging on events entirely, so nothing it fails to show us means anything.
    WatcherDied,

    /// A pass could not scan the root, or could not see all of it. A view with holes in it is not an observation.
    ScanFailed,
}

impl BreakCause {
    /// Does this cause leave the root UNWATCHED, rather than merely out of date? A dead watcher and a lost root do -
    /// nobody is observing that tree any more - so they must not leave behind a state in which the next complete scan
    /// can open a fresh epoch and start reaping on the strength of a watcher that no longer exists.
    pub fn blinding(self) -> bool {
        matches!(self, BreakCause::RootLost | BreakCause::WatcherDied)
    }

    /// Kotlin `name` (and `toString`): the constant as declared, which the break log line prints.
    pub fn name(self) -> &'static str {
        match self {
            BreakCause::Overflow => "OVERFLOW",
            BreakCause::CoverageLost => "COVERAGE_LOST",
            BreakCause::WatchKeyCancelled => "WATCH_KEY_CANCELLED",
            BreakCause::IdentityRebind => "IDENTITY_REBIND",
            BreakCause::RootLost => "ROOT_LOST",
            BreakCause::WatcherDied => "WATCHER_DIED",
            BreakCause::ScanFailed => "SCAN_FAILED",
        }
    }
}

#[cfg(test)]
#[path = "../../../plainbase-testkit/tests/support/log_capture.rs"]
mod log_capture;

#[cfg(test)]
mod tests {
    use std::sync::{Barrier, Mutex};

    use indexmap::IndexMap;

    use super::*;
    use crate::root::{
        AbsenceProof, BindingEpoch, GitCheckpointAdvance, ProofSource, RootedPageId,
    };
    use crate::service::{IdProvider, UuidV7IdProvider};

    // The observation state machine: **an OPENING scan proves nothing; only a CONFIRMATION scan can.**
    //
    // Every row here is about the ASYMMETRY, because that is the whole safety argument. An epoch must have SEEN a page
    // before it may say the page is gone - so a re-registration on a bare mountpoint opens an epoch that is powerless
    // over the corpus it never witnessed, and no break, restart or rebind can be laundered into retroactive authority.

    /// The durable token, in memory: `revoke` mints, `apply_proofs` is nobody's business here.
    #[derive(Default)]
    struct Tokens {
        tokens: Mutex<HashMap<RootName, ObservationId>>,
    }

    impl RetirementRepository for Tokens {
        fn apply_proofs(
            &self,
            _: &[AbsenceProof],
            _: &HashSet<RootedPageId>,
            _: &dyn Fn() -> HashSet<RootName>,
            _: &[GitCheckpointAdvance],
        ) -> Result<IndexSet<RootedPageId>, StoreError> {
            Ok(IndexSet::new())
        }

        fn git_head(&self, _: &RootName) -> Result<Option<String>, StoreError> {
            Ok(None)
        }

        fn observation(&self, root: &RootName) -> Result<ObservationId, StoreError> {
            let mut tokens = self.tokens.lock().unwrap();
            Ok(*tokens.entry(root.clone()).or_insert(ObservationId::new(1)))
        }

        fn binding_epoch(&self, _: &RootName) -> Result<BindingEpoch, StoreError> {
            Ok(BindingEpoch::new(0))
        }

        fn observations(&self) -> Result<IndexMap<RootName, ObservationId>, StoreError> {
            let tokens = self.tokens.lock().unwrap();
            Ok(tokens
                .iter()
                .map(|(root, id)| (root.clone(), *id))
                .collect())
        }

        fn revoke(&self, root: &RootName) -> Result<ObservationId, StoreError> {
            let next = self.observation(root)?.next();
            self.tokens.lock().unwrap().insert(root.clone(), next);
            Ok(next)
        }
    }

    fn handbook() -> RootName {
        RootName::require("handbook").unwrap()
    }

    fn extra() -> RootName {
        RootName::require("extra").unwrap()
    }

    fn path(value: &str) -> TreePath {
        TreePath::require(value).unwrap()
    }

    fn binding(value: &str) -> BindingRef {
        BindingRef {
            path: path(value),
            id: UuidV7IdProvider.next(),
        }
    }

    fn epoch_over(convergence: Arc<RootConvergence>) -> ObservationEpoch {
        ObservationEpoch::new(Arc::new(Tokens::default()), convergence)
    }

    fn watching(root: &RootName) -> ObservationEpoch {
        let epochs = epoch_over(Arc::new(RootConvergence::new()));
        epochs.observing(root).unwrap();
        epochs
    }

    fn paths(values: &[&TreePath]) -> HashSet<TreePath> {
        values.iter().map(|path| (*path).clone()).collect()
    }

    fn durable(bindings: &[&BindingRef]) -> IndexSet<BindingRef> {
        bindings.iter().map(|binding| (*binding).clone()).collect()
    }

    fn gone(confirmation: &EpochConfirmation) -> Vec<&BindingRef> {
        confirmation.gone().iter().collect()
    }

    /// The pass capability `scanned` demands; the fold reads nothing from it.
    fn stamps() -> PassStamps {
        PassStamps::for_tests(HashMap::new(), HashMap::new())
    }

    /// One PASS over `root`, in production's own order: [`ObservationEpoch::establish`] settles the epoch this pass will
    /// reason from - which is where an OPEN now happens, above any evidence, so its revoke can never be mistaken for a
    /// mid-pass break (revoke-before-stamp) - and only then does the scan speak. Every ported row below is a
    /// sequence of passes, so folding both halves in here is what keeps them modelling the real thing rather than a
    /// state machine driven by hand.
    ///
    /// Every ported row below is also about the WITNESSED-vs-ABSENT split, over a tree with nothing UNREAD - so it says
    /// so once, here, rather than twenty-two times.
    ///
    /// The THIRD answer (a page the walk enumerated and the read could not produce - neither witnessed nor absent) is
    /// `UnreadPageIsNotAbsentTest`'s subject. Note the PRODUCTION signature takes `unread` EXPLICITLY and has NO
    /// DEFAULT: a safety input that silently defaults to the optimistic value ("nothing was unread") is precisely how
    /// it came to be missing in the first place, and it reaped pages that were sitting on disk.
    fn scanned(
        epochs: &ObservationEpoch,
        root: &RootName,
        witnessed: &[&TreePath],
        durable: &IndexSet<BindingRef>,
    ) -> Option<EpochConfirmation> {
        epochs.establish(root).unwrap();
        epochs
            .scanned(&stamps(), root, &paths(witnessed), &HashSet::new(), durable)
            .unwrap()
    }

    #[test]
    fn quiet_shutdown_revokes_the_token_and_disarms_a_finishing_scan() -> Result<(), StoreError> {
        let root = handbook();
        let epochs = watching(&root);
        let page = binding("guides/deploy.md");
        let durable = durable(&[&page]);
        scanned(&epochs, &root, &[&page.path], &durable);
        let in_flight = epochs.establish(&root)?.unwrap();
        let stale_snapshot = HashMap::clone(&epochs.load());

        let capture = super::log_capture::LogCapture::new(tracing::Level::WARN, None);
        tracing::subscriber::with_default(capture.clone(), || epochs.stop_observing(&root))?;

        assert_ne!(epochs.retirements.observation(&root)?, in_flight);
        // A callback may have prepared its holder update before shutdown revoked the token.
        epochs.store(stale_snapshot);
        assert_eq!(
            epochs.scanned(&stamps(), &root, &HashSet::new(), &HashSet::new(), &durable)?,
            None
        );
        assert!(epochs.establish(&root)?.is_none());
        assert!(!epochs.is_open(&root)?);
        assert!(
            super::log_capture::captured(&capture)
                .iter()
                .all(|(message, _)| !message.contains("BROKE"))
        );
        Ok(())
    }

    #[test]
    fn an_opening_scan_mints_no_proofs_it_has_nothing_to_compare_against_and_retroactive_authority_is_the_decoy_hole()
     {
        let handbook = handbook();
        let epochs = watching(&handbook);
        let stranded = durable(&[&binding("guides/deploy.md"), &binding("guides/rollback.md")]);

        // 500 durable rows, a 3-page tree: the handbook decoy. The scan is complete, the coverage is whole, the tree
        // is stable - and it STILL proves nothing, because this epoch has never seen the pages it is being asked about.
        assert_eq!(
            scanned(&epochs, &handbook, &[&path("decoy.md")], &stranded),
            None
        );
        assert!(epochs.is_open(&handbook).unwrap());
    }

    #[test]
    fn a_confirmation_scan_reaps_a_page_deleted_since_the_base_this_is_what_makes_an_online_delete_converge()
     {
        let handbook = handbook();
        let epochs = watching(&handbook);
        let deploy = binding("guides/deploy.md");
        let rollback = binding("guides/rollback.md");
        let durable = durable(&[&deploy, &rollback]);

        scanned(
            &epochs,
            &handbook,
            &[&deploy.path, &rollback.path],
            &durable,
        ); // the base
        let confirmation =
            scanned(&epochs, &handbook, &[&rollback.path], &durable).expect("a confirmation");

        assert_eq!(gone(&confirmation), [&deploy]);
    }

    #[test]
    fn a_break_then_a_re_open_grants_no_authority_over_pages_the_new_epoch_never_witnessed() {
        let handbook = handbook();
        let epochs = watching(&handbook);
        let deploy = binding("guides/deploy.md");
        let durable = durable(&[&deploy]);
        scanned(&epochs, &handbook, &[&deploy.path], &durable); // an epoch that HAS seen it

        // The break is the whole point: past it, this observation has a hole in it, and a hole is exactly as
        // consistent with an unmount as with an `rm`. So the next PASS re-OPENS rather than confirming...
        epochs.broke(&handbook, BreakCause::Overflow).unwrap();
        assert!(!epochs.is_open(&handbook).unwrap());

        // ...and the re-opened epoch has witnessed NOTHING of the page, so it cannot say a word about its absence -
        // however many times it looks. The decoy hole stays closed.
        assert_eq!(scanned(&epochs, &handbook, &[], &durable), None);
        // An epoch really was re-opened: without this the rows above would also hold if nothing ever opened again,
        // which is the same assertion passing for the opposite reason.
        assert!(epochs.is_open(&handbook).unwrap());
        assert_eq!(scanned(&epochs, &handbook, &[], &durable), None);
    }

    #[test]
    fn the_scoping_rule_a_durable_row_absent_from_the_base_scan_stays_in_limbo_no_matter_how_healthy_the_epoch_is()
     {
        let handbook = handbook();
        let epochs = watching(&handbook);
        let seen = binding("guides/deploy.md");
        let never_seen = binding("guides/never-witnessed.md"); // a row on a submount that was down at base time
        let durable = durable(&[&seen, &never_seen]);

        scanned(&epochs, &handbook, &[&seen.path], &durable); // base: witnesses ONE of the two
        let confirmation = scanned(&epochs, &handbook, &[], &durable).expect("a confirmation");

        // The one it READ is proven gone. The one it never read is not evidence of anything, and no amount of
        // subsequent good health promotes it - the epoch's authority is scoped to its witness set, permanently.
        assert_eq!(gone(&confirmation), [&seen]);
    }

    #[test]
    fn a_root_nobody_is_watching_earns_no_epoch_at_all_two_scans_with_an_rm_between_them_are_just_two_scans()
     {
        let handbook = handbook();
        let epochs = epoch_over(Arc::new(RootConvergence::new())); // no observing(): the watcher was never installed
        let deploy = binding("guides/deploy.md");

        assert_eq!(
            scanned(&epochs, &handbook, &[&deploy.path], &durable(&[&deploy])),
            None
        );
        assert!(!epochs.is_open(&handbook).unwrap());
        assert_eq!(scanned(&epochs, &handbook, &[], &durable(&[&deploy])), None);
    }

    #[test]
    fn partial_watch_coverage_opens_no_epoch_and_kills_an_open_one_an_unwatched_subtree_raises_no_event_at_all()
     {
        let handbook = handbook();
        let convergence = Arc::new(RootConvergence::new());
        let epochs = epoch_over(Arc::clone(&convergence));
        epochs.observing(&handbook).unwrap();
        let deploy = binding("guides/deploy.md");
        let durable = durable(&[&deploy]);
        scanned(&epochs, &handbook, &[&deploy.path], &durable);

        convergence.record(&handbook, false);
        assert_eq!(scanned(&epochs, &handbook, &[], &durable), None);
        assert!(!epochs.is_open(&handbook).unwrap());

        // And it does not reopen while the coverage is STILL partial - which is the case the transition report cannot
        // cover, because a condition that persists reports nothing further.
        assert_eq!(scanned(&epochs, &handbook, &[&deploy.path], &durable), None);
        assert!(!epochs.is_open(&handbook).unwrap());
    }

    #[test]
    fn a_blinding_break_the_watcher_died_returns_the_root_to_unobserved_a_dead_watcher_cannot_anchor_a_new_epoch()
     {
        let handbook = handbook();
        let epochs = watching(&handbook);
        let deploy = binding("guides/deploy.md");
        let durable = durable(&[&deploy]);
        scanned(&epochs, &handbook, &[&deploy.path], &durable);

        epochs.broke(&handbook, BreakCause::WatcherDied).unwrap();

        // An ORDINARY break would let the next complete scan open a fresh epoch. This one must not: there is no
        // watcher behind it any more, so nothing would ever report the next gap.
        assert_eq!(scanned(&epochs, &handbook, &[&deploy.path], &durable), None);
        assert!(!epochs.is_open(&handbook).unwrap());
    }

    #[test]
    fn a_revoked_token_kills_the_epoch_even_when_the_map_still_says_open_the_durable_token_is_the_fact_not_this_holder()
     {
        let handbook = handbook();
        let tokens = Arc::new(Tokens::default());
        let epochs = ObservationEpoch::new(tokens.clone(), Arc::new(RootConvergence::new()));
        epochs.observing(&handbook).unwrap();
        let deploy = binding("guides/deploy.md");
        let durable = durable(&[&deploy]);
        scanned(&epochs, &handbook, &[&deploy.path], &durable);

        // A break lands on a watcher thread: it revokes the token, and updates the map AFTERWARDS. Revoke WITHOUT
        // the map update - the exact state a lost race leaves behind, where the map still reads OPEN - and the epoch
        // must be dead anyway. That is what makes the holder's blind stores safe: the token is the fact.
        tokens.revoke(&handbook).unwrap();

        // It proves NOTHING (the invariant), and the next pass RE-OPENS on the fresh token (the state machine: a break
        // closes an epoch, and the pass after it earns a new one whose authority starts empty).
        assert_eq!(scanned(&epochs, &handbook, &[], &durable), None);

        // ...and the epoch it just opened witnessed nothing, so it still cannot touch the page.
        assert_eq!(scanned(&epochs, &handbook, &[], &durable), None);
    }

    #[test]
    fn a_scan_does_not_re_open_an_epoch_a_break_just_closed_the_reopen_belongs_to_the_next_pass_over_a_later_witness()
     {
        let handbook = handbook();
        let epochs = watching(&handbook);
        let deploy = binding("guides/deploy.md");
        let durable = durable(&[&deploy]);
        scanned(&epochs, &handbook, &[&deploy.path], &durable); // a live epoch that HAS seen it

        // The break lands after this pass already took its evidence. The PRODUCTION signature is called directly here,
        // NOT the establish-then-scan helper: the helper would re-open the epoch first and hide the very arm under test.
        epochs.broke(&handbook, BreakCause::Overflow).unwrap();
        let confirmation = epochs
            .scanned(
                &stamps(),
                &handbook,
                &paths(&[&deploy.path]),
                &HashSet::new(),
                &durable,
            )
            .unwrap();

        // It mints nothing - and, the part that matters, it opens NOTHING either. Re-opening here would seed the new
        // epoch with the witness set of a scan taken BEFORE the break, so the next pass would "confirm" a delete across
        // the very gap this break reported. That epoch is the next pass's to open, over a witness gathered after it.
        assert_eq!(confirmation, None);
        assert!(!epochs.is_open(&handbook).unwrap());
    }

    #[test]
    fn epochs_are_per_root_a_break_in_one_root_leaves_the_others_authority_untouched() {
        let (handbook, extra) = (handbook(), extra());
        let epochs = watching(&handbook);
        epochs.observing(&extra).unwrap();
        let here = binding("guides/deploy.md");
        let there = binding("notes/rollback.md");
        scanned(&epochs, &handbook, &[&here.path], &durable(&[&here]));
        scanned(&epochs, &extra, &[&there.path], &durable(&[&there]));

        epochs.broke(&handbook, BreakCause::Overflow).unwrap();

        assert_eq!(scanned(&epochs, &handbook, &[], &durable(&[&here])), None);
        assert!(scanned(&epochs, &extra, &[], &durable(&[&there])).is_some());
    }

    #[test]
    fn an_unread_page_is_neither_witnessed_nor_absent_so_a_confirmation_scan_does_not_call_it_gone()
    {
        let handbook = handbook();
        let epochs = watching(&handbook);
        let deploy = binding("guides/deploy.md");
        let rollback = binding("notes/rollback.md");
        let durable = durable(&[&deploy, &rollback]);
        scanned(
            &epochs,
            &handbook,
            &[&deploy.path, &rollback.path],
            &durable,
        ); // the base witnesses both

        // The walk still saw `notes/rollback.md`, the read did not produce it, and `guides/deploy.md` is truly gone.
        epochs.establish(&handbook).unwrap();
        let confirmation = epochs
            .scanned(
                &stamps(),
                &handbook,
                &HashSet::new(),
                &paths(&[&rollback.path]),
                &durable,
            )
            .unwrap()
            .expect("the absent page is confirmed");

        assert_eq!(gone(&confirmation), [&deploy]);
    }

    #[test]
    fn a_confirmation_keeps_the_token_the_epoch_opened_under_and_the_durable_order() {
        let handbook = handbook();
        let epochs = watching(&handbook);
        // Ids are minted in creation order (zeta, alpha, mid), and `durable` holds mid, zeta, alpha: neither path order
        // nor id order, so only `durable`'s own order can produce the result.
        let rows = [binding("zeta.md"), binding("alpha.md"), binding("mid.md")];
        let durable = durable(&[&rows[2], &rows[0], &rows[1]]);
        let opened = epochs
            .establish(&handbook)
            .unwrap()
            .expect("an epoch opens");
        epochs
            .scanned(
                &stamps(),
                &handbook,
                &paths(&[&rows[0].path, &rows[1].path, &rows[2].path]),
                &HashSet::new(),
                &durable,
            )
            .unwrap();

        assert_eq!(epochs.establish(&handbook).unwrap(), Some(opened));
        let confirmation = epochs
            .scanned(
                &stamps(),
                &handbook,
                &HashSet::new(),
                &HashSet::new(),
                &durable,
            )
            .unwrap()
            .expect("all three are gone");

        assert_eq!(confirmation.observation_id(), opened);
        assert_eq!(gone(&confirmation), [&rows[2], &rows[0], &rows[1]]);
    }

    #[test]
    fn a_break_racing_a_confirmation_scan_always_leaves_the_epoch_dead() {
        // A watcher-thread break and the rebuild's store race on the holder; a lost write can leave the map reading
        // OPEN, but the break's revoke moved the token, so the epoch is dead on every interleaving. Repeated, because
        // only some interleavings lose the write.
        let handbook = handbook();
        let deploy = binding("guides/deploy.md");
        let durable = durable(&[&deploy]);
        let witnessed = paths(&[&deploy.path]);
        for _ in 0..200 {
            let epochs = watching(&handbook);
            scanned(&epochs, &handbook, &[&deploy.path], &durable);
            let start = Barrier::new(2);
            std::thread::scope(|scope| {
                scope.spawn(|| {
                    start.wait();
                    epochs.broke(&handbook, BreakCause::Overflow).unwrap();
                });
                scope.spawn(|| {
                    start.wait();
                    epochs
                        .scanned(&stamps(), &handbook, &witnessed, &HashSet::new(), &durable)
                        .unwrap();
                });
            });
            assert!(!epochs.is_open(&handbook).unwrap());
        }
    }

    #[test]
    fn break_causes_carry_the_kotlin_names_and_blinding_flags() {
        let all = [
            (BreakCause::Overflow, "OVERFLOW", false),
            (BreakCause::CoverageLost, "COVERAGE_LOST", false),
            (BreakCause::WatchKeyCancelled, "WATCH_KEY_CANCELLED", false),
            (BreakCause::IdentityRebind, "IDENTITY_REBIND", false),
            (BreakCause::RootLost, "ROOT_LOST", true),
            (BreakCause::WatcherDied, "WATCHER_DIED", true),
            (BreakCause::ScanFailed, "SCAN_FAILED", false),
        ];
        for (cause, name, blinding) in all {
            assert_eq!((cause.name(), cause.blinding()), (name, blinding));
        }
    }

    #[test]
    fn the_holder_is_shared_across_threads() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ObservationEpoch>();
        assert_send_sync::<EpochConfirmation>();
    }

    // The EPOCH proof mint stamps a proof with the token the epoch was
    // opened under, which the confirmation carries, and the binding epoch the pass captured; its covers are the
    // confirmation's `gone`, in order.
    #[test]
    fn the_epoch_mint_takes_the_confirmations_token_and_the_passs_binding_epoch()
    -> Result<(), &'static str> {
        let handbook = handbook();
        let rows = [binding("zeta.md"), binding("alpha.md")];
        let confirmation =
            EpochConfirmation::new(ObservationId::new(5), durable(&[&rows[1], &rows[0]]))
                .ok_or("nonempty bindings should confirm the epoch")?;
        let stamps = PassStamps::for_tests(
            HashMap::from([(handbook.clone(), ObservationId::new(99))]),
            HashMap::from([(handbook.clone(), BindingEpoch::new(9))]),
        );
        let proof = AbsenceProof::epoch(&stamps, handbook.clone(), confirmation);
        assert_eq!(
            (
                proof.root(),
                proof.source(),
                proof.observation_id(),
                proof.binding_epoch()
            ),
            (
                &handbook,
                ProofSource::Epoch,
                ObservationId::new(5),
                BindingEpoch::new(9)
            )
        );
        assert_eq!(
            proof.covers().iter().collect::<Vec<_>>(),
            [&rows[1], &rows[0]]
        );
        Ok(())
    }

    #[test]
    fn an_epoch_confirmation_that_names_nothing_gone_is_refused() {
        assert!(EpochConfirmation::new(ObservationId::new(1), IndexSet::new()).is_none());
    }

    #[test]
    fn concurrent_publication_reads_only_complete_published_values() {
        let epochs = epoch_over(Arc::new(RootConvergence::new()));
        let snapshots: Vec<_> = (0..8)
            .map(|i| {
                let open = Epoch::Open(Open {
                    observation_id: ObservationId::new(i),
                    witnessed: Arc::new(HashSet::from([
                        path(&format!("a{i}.md")),
                        path(&format!("b{i}.md")),
                    ])),
                });
                HashMap::from([(handbook(), open.clone()), (extra(), open)])
            })
            .collect();
        epochs.store(snapshots[0].clone());
        let start = std::sync::Barrier::new(snapshots.len());
        std::thread::scope(|scope| {
            for next in &snapshots {
                let (epochs, snapshots, start) = (&epochs, &snapshots, &start);
                scope.spawn(move || {
                    start.wait();
                    for _ in 0..128 {
                        epochs.store(next.clone());
                        let read = epochs.load();
                        assert!(snapshots.iter().any(|value| value == read.as_ref()));
                        assert_eq!(read.len(), 2);
                        assert_eq!(read[&handbook()], read[&extra()]);
                    }
                });
            }
        });
        assert!(
            snapshots
                .iter()
                .any(|value| value == epochs.load().as_ref())
        );
    }

    #[test]
    fn a_store_for_one_root_shares_every_other_roots_witness_set() {
        let (handbook, extra) = (handbook(), extra());
        let epochs = watching(&handbook);
        let deploy = binding("guides/deploy.md");
        scanned(&epochs, &handbook, &[&deploy.path], &durable(&[&deploy]));
        let witnessed = |epochs: &ObservationEpoch| match epochs.load().get(&handbook) {
            Some(Epoch::Open(open)) => Arc::clone(&open.witnessed),
            other => panic!("expected an open epoch, got {other:?}"),
        };
        let before = witnessed(&epochs);

        epochs.observing(&extra).unwrap();

        assert!(Arc::ptr_eq(&before, &witnessed(&epochs)));
    }
}
