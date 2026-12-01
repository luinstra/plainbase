//! Port of `server/src/main/kotlin/com/plainbase/domain/content/ContentStore.kt`.

use std::error::Error;

use crate::content::{ContentEntry, ScanResult, TreePath};
use crate::principal::EditGrant;
use crate::root::BreakCause;
use crate::service::RootStoreError;

/// The single internal interface to the content tree: a small port over a tree of Markdown files, assets, and
/// metadata, whatever backend holds the authoritative bytes.
///
/// The store speaks [`TreePath`] exclusively: no caller ever hands it a raw string path or a filesystem path. NFC
/// normalization happens at the adapter boundary in both directions, so a backend-side NFD-named entry scans to an NFC
/// [`TreePath`] and a read of an NFC [`TreePath`] reaches the correct stored bytes via the retained raw name.
///
/// Local and object stores return [`RootStoreError`] from scans, reads, writes and watch construction.
/// `Io` represents an IO failure; mutation operations can also report an unavailable root. `list` serves the
/// scan snapshot and `stat` maps IO failures to `None`, so neither needs an error channel. The availability
/// probe can fail and therefore returns a `Result`.
pub trait ContentStore: Send + Sync {
    /// Whether the backing tree is currently available to serve reads.
    ///
    /// Local stores probe their readable, searchable root. Object-backed stores answer `true` before a mirror probe is
    /// bound; afterwards they require local mirror reachability and reject a blank mirror when the latest published
    /// bucket LIST held pages. This is local mirror reachability/identity, not a network-health or write-capability
    /// check; a read-only mirror remains available.
    // A tree swap invokes the rebind callback, which reports IDENTITY_REBIND through BootRootSignals.
    // Epoch revocation or boot-drain failures propagate as Other through the store's exit classifier,
    // entry guard, watcher liveness check and RootLossClassifier::mark_if_gone. IndexSourceReader fails
    // the rebuild pass; an idle watcher probe ends its worker. Worker failure reports WATCHER_DIED before
    // on_failure marks the root. The store rebinds before announcing the swap, so later probes report live
    // without retrying the announcement. ObservationEpoch revokes before advancing the epoch, so a failed
    // revoke loses the break.
    fn available(&self) -> Result<bool, RootStoreError>;

    /// Recursively scans the content tree, honoring the configured ignore rules, and returns the indexed entries plus
    /// any scan issues (e.g. NFC path collisions).
    ///
    /// Each indexed file retains its raw on-disk name so subsequent reads of a collision winner reach the winner's
    /// bytes, not the loser's.
    // IndexSourceReader contains scan failures through root-loss classification, skipping the root;
    // AdoptionPass runs the scan under RootLossClassifier::guarding.
    fn scan(&self) -> Result<ScanResult, RootStoreError>;

    /// Reads the full bytes of the file at `path`, or `None` if no such file is indexed.
    ///
    /// The read goes through the scan-retained raw on-disk name so a collision winner's content is served even when
    /// its raw name is the non-NFC byte-form.
    ///
    /// A read that FEEDS A DECISION - one whose failure would drive a durable rewrite or a not-found wire answer - must
    /// use [`ContentStore::read_classified`] instead: a bare `None` here cannot tell a deleted FILE from a downed ROOT,
    /// and they are not the same answer (ADR-0011).
    // Reads can fail during file IO. Production consumers outside the stores use classified reads instead.
    fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError>;

    /// [`ContentStore::read`], CLASSIFIED - as far as a STORE can honestly go, which is not all the way.
    ///
    /// EVERY rooted read whose FAILURE would drive a durable rewrite or a not-found WIRE answer calls this and never
    /// `read`: neither a bare `None` nor a raw IO failure can distinguish "no bytes here" from a downed root, and the
    /// two must never produce the same answer. Telling an agent "page gone" for a root whose disk is unmounted is the
    /// exact lie ADR-0011 forbids.
    ///
    /// It returns [`StoreRead`], NOT [`ContentRead`]: a store knows about BYTES, not about PAGES. "There is nothing at
    /// that path" ([`StoreRead::NoBytes`]) is the whole of what it can say, and turning that into "this page was
    /// deleted" needs the durable index, which a store has never heard of. The domain's `AbsenceClassifier` makes that
    /// call, in one place, for every consumer.
    ///
    /// The liveness probe fires ONLY on a failure, so the hot read path is untouched. `read` itself is left exactly as
    /// it is: reading for RENDERING is unchanged; only reading to DECIDE is classified.
    // AbsenceClassifier::read propagates IO failures on a live root to its callers' error handlers.
    // A downed root stays Ok(StoreRead::RootDown), never an Err.
    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError>;

    /// Lists the immediate children (files and folders) of the directory at `dir`, or of the content root when `dir`
    /// is `None`. Ignored entries are excluded.
    fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry>;

    /// Returns lightweight stat for the entry at `path`, or `None` if it is not indexed.
    fn stat(&self, path: &TreePath) -> Option<ContentStat>;

    /// Atomically CREATES-OR-REPLACES the single file at `path` with `bytes`, **making missing parent directories**.
    /// Unconditional, last-writer-wins: no precondition is checked, and any stage failing FAILS rather than returning a
    /// typed result.
    ///
    /// **Not a content-mutation surface, and the parent creation is why.** A tree whose root has been deleted or
    /// unmounted is RECREATED by this call - as a partial skeleton holding only the pages the caller happened to write,
    /// at wherever that path now resolves. Anything patching a page that is supposed to ALREADY EXIST wants
    /// [`ContentStore::compare_and_swap_write`] instead, which replaces a file it resolved and creates nothing; anything
    /// making a genuinely new page wants [`ContentStore::create_exclusive`], which enforces containment. The remaining
    /// caller is the object backend's local MIRROR apply, whose target is derived DATA_DIR state that is CONTRACTUALLY
    /// allowed to be absent and re-materialized from the bucket - the one place "make the parents" is the correct
    /// answer rather than a resurrection. The local authoritative adapter rejects this entry point; object storage
    /// reaches a separate internal mirror-materialization capability.
    ///
    /// Each intended write is logged (path) before it is performed, so an interrupted run is detectable.
    // Only internal object-mirror materialization reaches this operation; authoritative local stores refuse it.
    // Materialization can fail, while a direct local-store call is a programming error.
    fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError>;

    /// The indexed-only, hash-guarded, identity-rechecked atomic write.
    ///
    /// A read-then-[`write`](ContentStore::write) split has a window (an external writer landing between the two) that
    /// could lose an update or write a ghost file. This resolves `path` ONCE to a single stored-content identity, reads
    /// its bytes, hashes them through `hasher` (the domain-owned frozen `CitationFactory::content_hash`, passed in so no
    /// adapter ever imports it), and, immediately before the atomic replace, rechecks that identity through the
    /// backend's own native mechanism (a file-key + mtime re-stat, a conditional-request precondition) so a concurrent
    /// external write since the read is DETECTED, not clobbered.
    ///
    /// Boundary honesty: this is best-effort detection of NON-cooperating external writers on the authority. It is NOT
    /// a global lock: two Plainbase processes are excluded by the DATA_DIR lock, and cooperating writers serialize on
    /// the `WritePipeline` monitor (which is why the recheck only ever guards against external writers).
    ///
    /// Returns the bytes verbatim on a [`CasResult::Written`] (no reserialization, no patcher); a
    /// [`CasResult::Mismatch`] when the stored hash differs from `base_hash` or an external write landed between the
    /// read and the replace; [`CasResult::Deleted`] when the indexed file is gone; and [`CasResult::Unreadable`] when
    /// the read/stat failed (permission/locked/partial/transient), with `target_mutated = true` when a non-atomic
    /// replacement failed midway and the target may have been partially replaced.
    // The write pipeline undoes its write-ahead mark on RootUnavailable, then propagates it as a 503.
    // AdoptionPass uses RootLossClassifier::guarding. Other failures, including IO on a live root,
    // reach the HTTP layer's catch-all 500 response.
    fn compare_and_swap_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError>;

    /// Exclusively creates the file at `path` with `bytes`, write-if-absent. Returns [`CreateResult::Created`] (with
    /// the written bytes' `hasher` hash) when the file did not exist and the create landed; [`CreateResult::Exists`]
    /// (carrying the REAL attempted stored [`TreePath`]) when a file is ALREADY at `path` (nothing written);
    /// [`CreateResult::Unreadable`] on a permission/transient failure.
    ///
    /// The existence check is the backend's own atomic create-if-absent (an O_EXCL-style exclusive create, a
    /// conditional-request precondition), NOT an index lookup, so a path the scan has not yet seen (a fresh create) is
    /// still protected against a racing second create, and a stale not-yet-indexed file is still detected. The same
    /// boundary-honesty framing as [`ContentStore::compare_and_swap_write`]: cooperating writers serialize on the
    /// `WritePipeline` monitor; the atomic create is the belt-and-suspenders against an external writer and the
    /// not-yet-scanned case. Parents are created as needed (mirroring [`ContentStore::write`]).
    // On RootUnavailable the write pipeline clears its write-ahead mark and propagates the edge's 503.
    // Other failures, including IO on a live root, reach the edge's catch-all 500 response.
    fn create_exclusive(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError>;

    /// The binary twin of [`ContentStore::create_exclusive`] for an uploaded asset: write-if-absent into a page's OWN,
    /// already-existing folder. It reuses the SAME containment guards as `create_exclusive` (the scan-skipped-name /
    /// excluded-subtree / symlinked-ancestor / outside-root refusals + the NFC-leaf collision guard) as ONE source of
    /// truth - never a re-derived weaker check - but differs in exactly two ways an asset demands and a page does not:
    ///
    ///  1. **It NEVER creates parent directories.** A page create legitimately mints a fresh nested folder; an asset
    ///     writes into THIS page's folder, which must already exist. Snapshot membership proves the page existed at
    ///     index time, not that its folder still exists at upload time, so if the resolved parent is absent (or is not
    ///     a directory) this returns [`CreateResult::ParentMissing`] rather than recreating the folder and stranding
    ///     the asset under a page-less directory.
    ///  2. **It fails closed.** It uses ONLY the no-0-byte-window hard-link O_EXCL write; on a filesystem where
    ///     hardlinks are unavailable it returns [`CreateResult::Unreadable`] instead of falling back to the
    ///     reserve-then-move path. Pages self-heal a reserve-then-move crash window via the `dirty_page` journal; an
    ///     asset has no such recovery, so a 0-byte reservation could permanently wedge future uploads behind a 409 -
    ///     fail closed instead.
    ///
    /// `hasher` is the frozen `CitationFactory::content_hash` (passed in so this adapter never imports it).
    ///
    /// `grant` is an unused compile-time witness that `PolicyService::check_edit` ran: the asset write is an EDIT, so
    /// the gated mutator cannot be reached without a minted [`EditGrant`].
    // GuardedMutatingFacade propagates failures to the edge: RootUnavailable becomes 503 root_unavailable,
    // while other failures, including IO on a live root, become the catch-all 500 response.
    fn write_asset_exclusive(
        &self,
        grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError>;

    /// Watches the content tree for changes, invoking `on_change` with each changed path until the returned handle is
    /// closed. The signal may be coarse or polled (a backend without native change events reconciles on an interval).
    /// Ignored entries (the same rules as [`ContentStore::scan`]) never produce a call.
    ///
    /// The path argument exists for logging; consumers are path-blind by design: an event's ONLY effect is scheduling
    /// the serialized full rebuild, never a direct state mutation. An event-queue overflow is delivered as the
    /// synthetic `<dyn ContentStore>::overflow()` path: the convergence operation is already a full pass, so overflow
    /// needs nothing beyond scheduling one.
    ///
    /// `on_failure` is invoked at most ONCE when the watch worker dies UNEXPECTEDLY (a watch-service fault) - not on a
    /// graceful close. It is one of the two things a watcher exists to notice, and it is the narrower one: an
    /// unexpected worker death would otherwise leave a healthy-looking server whose changes silently stop converging.
    ///
    /// `on_coverage` reports how much of the tree the watcher can actually SEE ([`WatchCoverage`]), and it is
    /// deliberately NOT a failure: a subtree the backend cannot register (the inotify watch limit, a permission-denied
    /// directory) degrades CONVERGENCE, never AVAILABILITY - the root is there, every byte of it serves, and the
    /// backend keeps converging it the slow way (a periodic full pass) while it retries the registration in place.
    /// Reporting it as a root fault would 503 a healthy root over a host-wide kernel limit, sticky until a restart that
    /// re-registers, re-fails and re-marks: an outage the server inflicts on itself and cannot leave. Both transitions
    /// are reported, so a raised limit or a fixed permission clears the flag with no restart.
    ///
    /// `on_break` is the observation-epoch seam, and it is the reason `on_change` stays UNINTERPRETED. An observation
    /// epoch turns "this scan does not see a page the last one did" into a DELETE, and that is only sound while the
    /// watch has had no GAP in it - so what the epoch needs from a watcher is not the kind of each event (an unmount, a
    /// rename-flip's `rm -rf`, a watcher fault all raise delete events, and on macOS the JDK watcher is a POLLER, so its
    /// "delete event" is a scan-diff and the proof would be circular) but the honest admission that events were MISSED.
    /// Every [`BreakCause`] revokes the root's observation wholesale. A backend that cannot report its own gaps must not
    /// call this at all: silence would be a claim of continuity it cannot make, so a store with nothing to say here
    /// simply never earns an epoch (the object backend's absence authority is its bucket LIST, not its poller).
    ///
    /// The other is ROOT LOSS, and a backend that watches a root MUST detect it (ADR-0011): a deleted or unmounted
    /// root does not necessarily fail its watcher and may raise no event at all, so a root with no write traffic has NO
    /// other detector - every one of them (the write probe, the rebuild probe) is driven by an operation somebody asked
    /// for. An undetected root loss is not a slow 503, it is a permanent 200 over carried-forward bytes. The local
    /// backend therefore probes the root on an interval and, on loss, marks it unavailable and schedules the converging
    /// pass; no callback is added here for it, because both mechanisms are ones the store already holds.
    // Watcher construction runs under the application's resource owner; a failure aborts the serve run.
    fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError>;
}

/// Kotlin's `ContentStore` companion object. It sits on the trait object because a trait with associated constants
/// cannot be a `dyn` type.
impl dyn ContentStore {
    /// The watcher close forecast used for shutdown diagnostics. Implementations must still join their worker after
    /// this forecast if it has not terminated.
    pub const WATCH_CLOSE_BOUND_MILLIS: i64 = 10_000;

    /// The synthetic path [`ContentStore::watch`] delivers on an event-queue overflow (consumers just schedule).
    // Kotlin's `OVERFLOW` is one value; this builds an equal one per call, which nothing can tell apart because no
    // caller compares it by identity (`rg "OVERFLOW"` over src/main finds only `onChange(ContentStore.OVERFLOW)`).
    pub fn overflow() -> TreePath {
        // The fixed overflow marker is a valid single path segment.
        TreePath::require("(overflow)").expect("(overflow) is a valid tree path")
    }
}

/// What a watch callback returns. An event callback's failure is logged and watching continues; a poll-loop
/// failure ends the worker, and an on_failure error escapes the worker. Adapters preserve these distinctions.
pub type WatchCallbackResult = Result<(), Box<dyn Error + Send + Sync>>;

/// The four callbacks of [`ContentStore::watch`]. They run on the watcher's own threads.
pub struct WatchCallbacks {
    pub on_change: Box<dyn Fn(&TreePath) -> WatchCallbackResult + Send + Sync>,
    /// The worker's failure: `Io` for an `IOException` from the watch service, `Other` for anything else.
    pub on_failure: Box<dyn Fn(RootStoreError) -> WatchCallbackResult + Send + Sync>,
    pub on_coverage: Box<dyn Fn(WatchCoverage) -> WatchCallbackResult + Send + Sync>,
    pub on_break: Box<dyn Fn(BreakCause) -> WatchCallbackResult + Send + Sync>,
}

impl std::fmt::Debug for WatchCallbacks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WatchCallbacks").finish_non_exhaustive()
    }
}

impl WatchCallbacks {
    /// Kotlin's defaults: `on_failure`, `on_coverage` and `on_break` do nothing.
    pub fn new(
        on_change: impl Fn(&TreePath) -> WatchCallbackResult + Send + Sync + 'static,
    ) -> WatchCallbacks {
        WatchCallbacks {
            on_change: Box::new(on_change),
            on_failure: Box::new(|_| Ok(())),
            on_coverage: Box::new(|_| Ok(())),
            on_break: Box::new(|_| Ok(())),
        }
    }
}

/// The handle [`ContentStore::watch`] returns: Kotlin's `AutoCloseable`.
pub trait WatchHandle: Send + Sync {
    /// Stops the watch and joins its worker, waiting past [`<dyn ContentStore>::WATCH_CLOSE_BOUND_MILLIS`] if it must.
    /// Repeated calls do nothing more. Dropping the handle does not close it; shutdown calls this explicitly so
    /// the resource owner can record a failure.
    // Only watch-service close failures escape. An interrupted join remembers the interruption and keeps waiting.
    // The server's resource owner records a close failure.
    fn close(&self) -> Result<(), RootStoreError>;
}

/// How much of a root's tree its watcher is actually watching - a CONVERGENCE fact, never an availability one (see
/// [`ContentStore::watch`]'s `on_coverage`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WatchCoverage {
    /// Every directory in the tree is registered: an edit anywhere converges within the change-to-visible bound.
    Whole,

    /// Part of the tree could not be registered (the inotify watch limit, an unreadable directory): edits under it
    /// raise no event, so they converge only on the backend's periodic full pass - slower, never never. The backend
    /// keeps retrying the registration, so this can go back to [`WatchCoverage::Whole`] without a restart.
    Partial,
}

/// **Everything a STORE can honestly say about a read.** It knows about BYTES; it does not know about pages, and it has
/// never heard of the durable index - so it cannot, and no longer may, decide that a page is DELETED.
///
/// A sealed RESULT rather than an `Err`, deliberately: several consumers must SWALLOW a root-down condition (leave an
/// APPLYING proposal APPLYING, leave a dirty journal row dirty, answer `base_drifted = true`) rather than propagate it,
/// and two blanket catch-alls already sitting on these paths would otherwise launder an honest 503 back into one of the
/// very codes ADR-0011 forbids.
// Bytes compare by content, matching the JVM server's identity-or-content equality. Equal values hash equally,
// but Rust's hash differs from the JVM server's wrapping content hash and must never be persisted.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum StoreRead {
    Bytes(Vec<u8>),

    /// There are no bytes at that path, on a root that IS live. **That is ALL it means.**
    ///
    /// It is NOT "the page was deleted". An empty mount point, a half-finished restore, a decoy tree and a real deletion
    /// produce the identical observation here, and no probe a store can run separates them - so the store hands the
    /// fact up and the domain decides what it MEANS (`AbsenceClassifier`).
    NoBytes,

    /// The backing tree is not traversable right now - NOTHING may be concluded about the file.
    RootDown,
}

/// **What the DOMAIN concludes** by combining a [`StoreRead`] with the durable index. The compiler makes each consumer
/// name its behavior for all four arms; a catch-all nobody remembered to narrow cannot swallow one.
///
/// The rule, and it closes a whole class of lies by REMOVING a check rather than adding one:
///
/// > A read for a page **the durable index HAS**, whose bytes the store cannot produce, is **503**.
/// > **404** only for a page the index does not have.
///
/// The adapter used to decide this from `available()`, and after an ext4 inode-reused replacement `available()` says
/// LIVE - so a read for a page sitting safe on an unmounted disk answered 404 ("drop your citations") and a CAS write
/// answered `page_deleted`. The index knew better the whole time; nobody asked it.
// Bytes compare by content, matching the JVM server's identity-or-content equality. The write pipeline and
// discussion page resolver compare only field-less variants or match on the variant. Equal bytes hash equally,
// but the hash differs from the JVM server's content hash and is not a persistent value.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ContentRead {
    Bytes(Vec<u8>),

    /// No bytes, AND the durable index does not have this page either. Nothing is in doubt: the honest **404**.
    ConfirmedAbsent,

    /// No bytes, BUT the durable index HAS a live binding for it. The page is in LIMBO - neither present nor proven
    /// gone - and the only honest answer is **503 `absence_unverified`: come back later**.
    ///
    /// **An `AbsenceUnknown` is never allowed to become a fact.** It ends every path in "we do not know yet", never in
    /// "it's gone": no 404, no `page_deleted`, no `rebase_target_gone`, no cleared recovery row, no adoption against a
    /// view we cannot verify. It self-heals the moment the page is witnessed again.
    AbsenceUnknown,

    /// The backing tree is not traversable right now - NOTHING may be concluded about the file.
    RootDown,
}

/// The outcome of [`ContentStore::compare_and_swap_write`].
// Mismatch bytes compare by content; the JVM server uses array identity. The write pipeline and AdoptionPass
// only match variants, so their behavior does not depend on this equality difference.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CasResult {
    /// The on-disk hash matched `base_hash` and the rename completed; `new_hash` is the written bytes' hash.
    Written { new_hash: String },

    /// The on-disk hash differed from `base_hash`, OR an external write landed between the read and the rename (the
    /// file-identity recheck fired). `current_bytes`/`current_hash` are the on-disk state at detection - both `None`
    /// when the file vanished concurrently.
    Mismatch {
        current_bytes: Option<Vec<u8>>,
        current_hash: Option<String>,
    },

    /// The indexed file is gone (deleted, or never indexed) - nothing to compare-and-swap against.
    Deleted,

    /// The read/stat failed (permission/locked/partial/transient FS); `cause` is diagnostic.
    ///
    /// `target_mutated` is true when the write may already be DURABLE at the authority even though the operation as a
    /// whole failed, so the pipeline RETAINS the write-ahead dirty mark (reconcile then commits the fully-landed write
    /// or drift-skips, never a silent corruption). Two backend-neutral cases raise it: (1) a local no-atomic-move
    /// copy-fallback that may have TRUNCATED/partially replaced the target on disk; (2) an object backend whose
    /// conditional PUT landed DURABLY at the bucket but whose local mirror apply then failed
    /// (`durable_but_unmirrored`). It stays false for every nothing-landed failure (a pre-send / atomic-move failure -
    /// nothing written), the default [`CasResult::unreadable`] keeps.
    Unreadable { cause: String, target_mutated: bool },
}

impl CasResult {
    /// Kotlin's positional `Unreadable(cause)`: `target_mutated` takes its default, false (nothing landed).
    pub fn unreadable(cause: impl Into<String>) -> CasResult {
        CasResult::Unreadable {
            cause: cause.into(),
            target_mutated: false,
        }
    }
}

/// The outcome of [`ContentStore::create_exclusive`] (write-if-absent).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CreateResult {
    /// The file did not exist and the create + atomic rename landed; `new_hash` is the written bytes' hash.
    Created { new_hash: String },

    /// A file already occupies `path`; nothing written. `path` is the REAL attempted target the route surfaces.
    Exists { path: TreePath },

    /// The target can never name content (containment): a path segment is ignored (dotfile/glob) or excluded
    /// (DATA_DIR), or an existing ancestor is a symlink / resolves outside the content root (links-are-not-content).
    /// NOTHING written. `reason` is diagnostic; the route maps it to a 4xx.
    Rejected { reason: String },

    /// The resolved parent directory is absent or is not a directory ([`ContentStore::write_asset_exclusive`] only):
    /// the page's folder vanished on disk between index time and the upload. NOTHING written, and - unlike
    /// `create_exclusive` - the missing dir is deliberately NOT recreated. The route maps this to 404.
    ParentMissing,

    /// The create failed (permission/locked/partial/transient); `cause` is diagnostic.
    ///
    /// `target_mutated` is true ONLY when the AUTHORITY may already hold the created bytes even though the create as a
    /// whole failed (a durable backend create whose follow-up apply failed). The pipeline then RETAINS the write-ahead
    /// dirty mark so reconcile commits a fully-landed create or drift-skips, never a silent loss of the recovery record.
    /// It stays false for every nothing-landed failure (atomicity means nothing landed = nothing written), which is the
    /// default [`CreateResult::unreadable`] keeps.
    Unreadable { cause: String, target_mutated: bool },
}

impl CreateResult {
    /// Kotlin's positional `Unreadable(cause)`: `target_mutated` takes its default, false (nothing landed).
    pub fn unreadable(cause: impl Into<String>) -> CreateResult {
        CreateResult::Unreadable {
            cause: cause.into(),
            target_mutated: false,
        }
    }
}

/// Lightweight metadata for a content entry - what a scan-free `stat` can cheaply provide.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ContentStat {
    pub path: TreePath,
    pub is_directory: bool,
    /// Kotlin `Long`.
    pub size_bytes: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    // An unreadable result leaves target_mutated false unless explicitly set.
    #[test]
    fn a_positional_unreadable_says_nothing_landed() {
        assert_eq!(
            CasResult::unreadable("EACCES"),
            CasResult::Unreadable {
                cause: "EACCES".to_owned(),
                target_mutated: false
            }
        );
        assert_eq!(
            CreateResult::unreadable("EACCES"),
            CreateResult::Unreadable {
                cause: "EACCES".to_owned(),
                target_mutated: false
            }
        );
    }

    // Byte equality depends on contents rather than allocation identity.
    #[test]
    fn bytes_results_are_equal_by_content() {
        let bytes = b"# Doc\n".to_vec();
        assert_eq!(
            StoreRead::Bytes(bytes.clone()),
            StoreRead::Bytes(bytes.clone())
        );
        assert_ne!(StoreRead::Bytes(bytes.clone()), StoreRead::NoBytes);
        assert_eq!(ContentRead::Bytes(bytes.clone()), ContentRead::Bytes(bytes));
        assert_ne!(
            ContentRead::Bytes(b"a".to_vec()),
            ContentRead::Bytes(b"b".to_vec())
        );
    }

    #[test]
    fn the_companion_names_the_overflow_path_and_the_close_forecast() {
        assert_eq!(<dyn ContentStore>::overflow().value(), "(overflow)");
        assert_eq!(<dyn ContentStore>::WATCH_CLOSE_BOUND_MILLIS, 10_000);
    }

    // The callbacks other than on_change default to doing nothing.
    #[test]
    fn watch_callbacks_default_everything_but_on_change_to_a_no_op() {
        let callbacks = WatchCallbacks::new(|path| Err(path.value().into()));
        let changed = (callbacks.on_change)(&<dyn ContentStore>::overflow());
        assert_eq!(changed.unwrap_err().to_string(), "(overflow)");
        assert!((callbacks.on_failure)(RootStoreError::Other("gone".into())).is_ok());
        assert!((callbacks.on_coverage)(WatchCoverage::Partial).is_ok());
        assert!((callbacks.on_break)(BreakCause::WatcherDied).is_ok());
    }

    // Not in the Kotlin suite. Callers hold the port and the watch handle as trait objects.
    #[test]
    fn the_port_and_the_watch_handle_are_object_safe() {
        let store: Option<&dyn ContentStore> = None;
        let handle: Option<Box<dyn WatchHandle>> = None;
        assert!(store.is_none() && handle.is_none());
    }
}
