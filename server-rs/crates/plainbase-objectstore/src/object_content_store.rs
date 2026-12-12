//! Serves bucket content from a local mirror and keeps it in sync with the bucket.

use std::collections::HashMap;
use std::error::Error;
use std::future::{Future, poll_fn};
use std::io;
use std::os::unix::fs::MetadataExt;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, Weak};
use std::task::Poll;
use std::thread::{self, JoinHandle, ThreadId};
use std::time::Duration;
use std::{fmt, fs};

use arc_swap::ArcSwapOption;
use indexmap::{IndexMap, IndexSet};
use plainbase_domain::compat;
use plainbase_domain::content::{
    CasResult, ContentEntry, ContentStat, ContentStore, CreateResult, ScanIssue, ScanResult,
    StoreRead, TreePath, WatchCallbackResult, WatchCallbacks, WatchHandle,
};
use plainbase_domain::principal::EditGrant;
use plainbase_domain::repository::StoreError;
use plainbase_domain::root::{
    BindingEpoch, ObjectManifest, ObjectManifestProvider, RootBinding, RowsAtStart,
};
use plainbase_domain::service::RootStoreError;
use plainbase_fs::{
    FileAtomics, GlobPathError, IgnoreRules, LocalContentStore, RealFileAtomics,
    absolute_normalized, is_blank, root_liveness_probe,
};
use tokio::sync::Semaphore;
use tokio_util::sync::CancellationToken;

use crate::{
    Cancelled, ClientError, FetchedObject, Listing, MirrorListedEntry, MirrorState,
    MirrorWriteError, ObjectBucketLister, ObjectGeneration, ObjectHistoryBundleStore, ObjectIo,
    ObjectListError, ObjectMirrorFiles, ObjectStoreClient, ObjectStoreException, PutCondition,
    PutOutcome, Stored, TwinScan, warn_if_mirror_folds_case,
};

const MARKDOWN: &str = "text/markdown";

// Consumers only schedule a full rebuild, so a single synthetic event covers bulk drift.
const OVERFLOW_THRESHOLD: usize = 16;
static CONSTRUCTIONS: AtomicUsize = AtomicUsize::new(0);

enum CasComparison {
    Ready(FetchedObject),
    Finished(CasResult),
}

enum CasAuthorityRead<T> {
    Found(T),
    Deleted,
    Failed(CasResult),
}

/// Large recovery transfers need more time than page operations. Keep a finite whole-request
/// deadline so a hung endpoint cannot block boot forever, and retain the ordinary connect bound.
pub const BUNDLE_TRANSFER_TIMEOUT_MILLIS: u64 = 10 * 60 * 1000;

/// Default maximum entries in a hydrate or poll fetch chunk. A larger chunk than the number of
/// permits lets each finished GET admit a new one, so cold hydrate pays the straggler tail per
/// chunk rather than per group of 64. This packed the 1,000-page startup drill into four chunks
/// and, with 64-way fetching, brought cold boot from 25.3 seconds to 9.6 seconds.
pub const FETCH_CHUNK: usize = 256;

/// Default number of concurrent fetches while hydrating. Polling fetches sequentially.
pub const FETCH_PARALLELISM: usize = 64;

/// Default per-chunk bound on bytes actually fetched while hydrating or polling.
pub const FETCH_BYTE_BUDGET: i64 = 64 * 1024 * 1024;

/// Packs ordered LIST entries for hydration or polling. LIST sizes are advisory; the GET cap
/// still bounds each body, including an oversized entry that gets a chunk of its own.
pub fn pack_for_fetch<K>(
    entries: impl IntoIterator<Item = (K, MirrorListedEntry)>,
    byte_budget: i64,
    count_cap: usize,
) -> Vec<Vec<(K, MirrorListedEntry)>> {
    // Use the production concurrency even when one caller fetches sequentially. A share of the
    // budget lets unknown sizes share chunks with known sizes instead of forcing solo GETs.
    let unknown_share = (byte_budget / FETCH_PARALLELISM as i64).max(1);
    let mut chunks = Vec::new();
    let mut chunk = Vec::new();
    let mut bytes = 0_i64;
    for entry in entries {
        let declared = entry.1.declared_size.unwrap_or(unknown_share);
        // Compare before adding so a lone oversized entry closes its chunk before any follower.
        // LIST emits nonnegative sizes. In-process callers can supply signed sizes, so use wrapping i64 subtraction.
        let would_exceed = bytes > byte_budget || declared > byte_budget.wrapping_sub(bytes);
        if !chunk.is_empty() && (would_exceed || chunk.len() == count_cap) {
            chunks.push(std::mem::take(&mut chunk));
            bytes = 0;
        }
        chunk.push(entry);
        bytes = if declared > i64::MAX.wrapping_sub(bytes) {
            i64::MAX
        } else {
            bytes.wrapping_add(declared)
        };
    }
    if !chunk.is_empty() {
        chunks.push(chunk);
    }
    chunks
}

/// A GET outcome for the hydrate and poll apply loops, in original chunk order.
#[derive(Debug)]
pub enum ChunkFetchOutcome<K> {
    /// The original LIST entry and the bytes and ETag actually returned by GET.
    Fetched {
        entry: (K, MirrorListedEntry),
        body: FetchedObject,
    },
    /// The listed key returned 404.
    Absent { key: K },
    /// The GET failed and the caller's failure handler has received its cause.
    Failed { key: K },
    /// The budget closed this chunk. Retain the entire entry for the next packing pass without
    /// warning, invalidating its local state, or failing a strict hydrate.
    Deferred { entry: (K, MirrorListedEntry) },
}

/// A refusal or cancellation of the whole fetch chunk, for the hydrate and poll callers.
#[derive(Debug, thiserror::Error)]
pub enum ChunkFetchError {
    /// A nonpositive budget would defer every entry on every pass.
    #[error("fetch byte budget must be at least 1 byte, was {0}")]
    InvalidByteBudget(i64),
    /// A chunk needs at least one permit to make progress.
    #[error("Semaphore should have at least 1 permit, but had {0}")]
    InvalidParallelism(usize),
    /// Poll shutdown or a cancelled GET aborted the chunk before apply.
    #[error(transparent)]
    Cancelled(#[from] Cancelled),
}

/// Failures that prevent hydration from finishing at boot.
#[derive(Debug, thiserror::Error)]
pub enum ObjectHydrateError {
    /// The derived mirror could not be created.
    #[error("{message}")]
    CreateMirror {
        message: String,
        #[source]
        source: io::Error,
    },
    /// The LIST self-check failed before publishing a generation.
    #[error("{0}")]
    List(#[source] ObjectStoreException),
    /// The host could not interpret the raw path used to check mirror presence.
    #[error("{0}")]
    Presence(#[from] GlobPathError),
    /// The whole fetch chunk failed before any of its outcomes could be applied.
    #[error("{0}")]
    Fetch(#[from] ChunkFetchError),
    /// The durable dirty journal could not be read before stale file deletion.
    #[error("{0}")]
    DirtyPaths(#[from] StoreError),
    /// The mirror could not be enumerated for stale file deletion.
    #[error("{0}")]
    MirrorWalk(#[from] RootStoreError),
    /// Restore cannot safely reconcile history with an incomplete mirror.
    #[error("{0}")]
    Strict(#[source] ObjectStoreException),
    /// Twin spellings in the bucket, or mirror entries (twin spellings, or a file or folder of
    /// the wrong kind at a listed path) that hydrate cannot replace safely.
    #[error("{0}")]
    Twins(#[source] ObjectStoreException),
}

/// Why a save or create must not PUT its key.
enum KeyRefusal {
    /// The listing holds the path as a folder.
    Folder(String),
    /// A listing conflict that only renaming a bucket key resolves.
    Listing(String),
    /// The mirror can never hold the key: it escapes the root or resolves through a link.
    Uncontained(String),
    /// The mirror spells the key another way, or could not check it. A later poll or a restart
    /// clears it.
    Mirror(String),
}

impl KeyRefusal {
    fn reason(&self) -> &str {
        match self {
            Self::Folder(reason)
            | Self::Listing(reason)
            | Self::Uncontained(reason)
            | Self::Mirror(reason) => reason,
        }
    }

    fn into_reason(self) -> String {
        match self {
            Self::Folder(reason)
            | Self::Listing(reason)
            | Self::Uncontained(reason)
            | Self::Mirror(reason) => reason,
        }
    }

    /// Maps a refused create: a listed folder at the path exists, a listing conflict or an
    /// uncontained key is rejected, and a mirror refusal is retryable. A parent the listing holds
    /// as a file is therefore rejected, while the mirror gates report a file parent as existing.
    fn into_create_result(self, path: &TreePath) -> CreateResult {
        match self {
            Self::Folder(_) => CreateResult::Exists { path: path.clone() },
            Self::Listing(reason) | Self::Uncontained(reason) => CreateResult::Rejected { reason },
            Self::Mirror(reason) => CreateResult::unreadable(reason),
        }
    }
}

/// Reads the durable rows and their epoch together, before a generation's first LIST page.
pub type RowsAtStartProvider = dyn Fn() -> Result<RowsAtStart, StoreError> + Send + Sync;

/// The poll guard runs once per candidate under the mirror apply lock. Looking up one path
/// avoids rebuilding the whole dirty set for every candidate.
pub type ObjectDirtyCheck = dyn Fn(&TreePath) -> Result<bool, StoreError> + Send + Sync;

/// Configuration shared by the mirror, bucket lister and history transfer.
pub struct ObjectContentStoreOptions {
    /// The derived mirror's local path. Construction never creates it.
    pub mirror_root: PathBuf,
    /// The endpoint, bucket and prefix identity stamped into each observed generation.
    pub binding: RootBinding,
    /// Empty, or the configured object prefix followed by a slash.
    pub key_prefix: String,
    /// Captures the rows and epoch together so the proof cannot borrow a newer epoch.
    pub rows_at_start: Arc<RowsAtStartProvider>,
    /// The same eligibility rules used by the local mirror.
    pub ignore_rules: IgnoreRules,
    /// Filesystem operations for applying raw bucket files.
    pub atomics: Arc<dyn FileAtomics>,
    /// Maximum actual bytes per fetch chunk before remaining entries are deferred.
    pub fetch_byte_budget: i64,
    /// Maximum concurrent GETs during hydration. Polling fetches sequentially.
    pub fetch_parallelism: usize,
    /// Time between poll cycles started by the content-store watch.
    pub poll_interval: Duration,
    /// Live dirty-journal lookup for the poll's apply and delete guards.
    /// Hydration takes its own snapshot.
    pub is_dirty: Arc<ObjectDirtyCheck>,
}

impl ObjectContentStoreOptions {
    /// Supplies ordinary mirror defaults. An offline store without an index has no rows to
    /// cover and its observations cannot establish that any indexed binding is gone.
    pub fn new(
        mirror_root: PathBuf,
        binding: RootBinding,
        key_prefix: String,
        poll_interval: Duration,
        is_dirty: Arc<ObjectDirtyCheck>,
    ) -> Self {
        Self {
            mirror_root,
            binding,
            key_prefix,
            rows_at_start: Arc::new(|| {
                Ok(RowsAtStart {
                    rows: IndexSet::new(),
                    binding_epoch: BindingEpoch::new(0),
                })
            }),
            ignore_rules: IgnoreRules::default(),
            atomics: Arc::new(RealFileAtomics),
            fetch_byte_budget: FETCH_BYTE_BUDGET,
            fetch_parallelism: FETCH_PARALLELISM,
            poll_interval,
            is_dirty,
        }
    }
}

impl fmt::Debug for ObjectContentStoreOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObjectContentStoreOptions")
            .finish_non_exhaustive()
    }
}

type MirrorProbe = Box<dyn Fn(&Path) -> bool + Send + Sync>;

/// A poll-cycle failure that reaches the watch loop's warning and retry boundary.
#[derive(Debug, thiserror::Error)]
pub enum ObjectPollError {
    /// A raw path could not be checked for mirror presence.
    #[error(transparent)]
    Presence(#[from] GlobPathError),
    /// The whole chunk failed for a reason other than stop.
    #[error(transparent)]
    Fetch(#[from] ChunkFetchError),
    /// The durable dirty mark could not be checked safely.
    #[error(transparent)]
    DirtyCheck(#[from] StoreError),
    /// The mirror could not be enumerated for stale file deletion.
    #[error(transparent)]
    MirrorWalk(#[from] RootStoreError),
    /// The callback failed; the next tick can still deliver a later change.
    #[error(transparent)]
    Callback(Box<dyn Error + Send + Sync>),
}

#[derive(Debug, Default)]
struct PollStop {
    token: CancellationToken,
    wait_lock: Mutex<()>,
    wake: Condvar,
}

impl PollStop {
    fn wait(&self, interval: Duration) -> bool {
        let wait = self
            .wait_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let _wait = self
            .wake
            .wait_timeout_while(wait, interval, |_| !self.token.is_cancelled())
            .unwrap_or_else(|error| error.into_inner());
        self.token.is_cancelled()
    }

    fn cancel(&self) {
        let _wait = self
            .wait_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        // Hold the wait mutex to avoid a missed wake between the stop check and sleep.
        self.token.cancel();
        self.wake.notify_all();
    }
}

/// Owns one poll worker. Close it before closing the object client.
#[derive(Debug)]
pub struct ObjectWatchHandle {
    stop: Arc<PollStop>,
    worker: Mutex<Option<JoinHandle<()>>>,
    worker_id: ThreadId,
    worker_lifetime: Weak<()>,
}

impl ObjectWatchHandle {
    /// Whether the poll loop has exited, for lifecycle checks.
    #[must_use]
    pub fn worker_has_exited(&self) -> bool {
        self.worker_lifetime.strong_count() == 0
    }
}

impl WatchHandle for ObjectWatchHandle {
    fn close(&self) -> Result<(), RootStoreError> {
        // A callback runs on this worker and cannot join itself.
        if thread::current().id() == self.worker_id {
            return Err(RootStoreError::Io(io::Error::other(
                "an object watcher cannot join its own callback thread",
            )));
        }
        self.stop.cancel();
        let mut worker = self
            .worker
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        // Keep the mutex through join so concurrent close callers wait for the same worker.
        // Rust never interrupts threads: cancel the exchange, wake the interval wait, and
        // join even if a callback is still running. The caller can then close the transport.
        if let Some(worker) = worker.take() {
            let _ = worker.join();
        }
        Ok(())
    }
}

struct ApplyGuard<'a> {
    #[cfg(debug_assertions)]
    _marker: crate::object_io::ApplyLockMarker,
    _lock: MutexGuard<'a, ()>,
}

/// The bucket owns the content. The local mirror is derived, deletable read state. Its reads
/// retain the local store's snapshot gates, NFC collision policy and retained raw filenames.
/// Git uses the same local tree for working paths. A network outage does not make it unavailable.
///
/// Writes must land in the bucket before they are applied locally. A recorded ETag means the
/// mirror bytes equal that bucket generation. Missing state requires a bucket read-back. Network
/// work uses the private runtime on the calling thread, outside the local apply lock.
/// Polling rechecks the recorded generation and live dirty state before applying a fetched key,
/// so a concurrent write or pending recovery keeps its bytes. Boot hydrates under the data
/// directory lock, with the first LIST serving as the credential and TLS self-check. Construction
/// leaves hydration explicit so a preview never creates the mirror.
///
/// Poll faults are transient and retried at the next tick, independent of mirror availability.
/// Each poll lists the whole bucket, so there is no registration coverage to lose. Hydration
/// deferrals are reported on the scan. Polling cannot witness a rebind between ticks and earns
/// no observation epoch. Only a complete LIST under the binding latch can support absence.
pub struct ObjectContentStore<C: ObjectStoreClient + ?Sized> {
    // The watch worker must share the same generation, mirror and apply lock as callers.
    shared: Arc<SharedStore<C>>,
}

struct SharedStore<C: ObjectStoreClient + ?Sized> {
    client: Arc<C>,
    // Writers already serialize on the pipeline monitor, so blocking the caller stalls one save at a time.
    io: Arc<ObjectIo>,
    mirror: Arc<LocalContentStore>,
    state: Arc<MirrorState>,
    binding: RootBinding,
    rows_at_start: Arc<RowsAtStartProvider>,
    key_prefix: String,
    mirror_root: PathBuf,
    ignore_rules: IgnoreRules,
    atomics: Arc<dyn FileAtomics>,
    fetch_byte_budget: i64,
    fetch_parallelism: usize,
    poll_interval: Duration,
    is_dirty: Arc<ObjectDirtyCheck>,
    // Publish only full, live LIST observations as immutable values. A failed page leaves the
    // previous generation in place, and a restarted store has no observation until it lists.
    generation: ArcSwapOption<ObjectGeneration>,
    // Bound by hydration to the tree it materializes. Before that, preview can read whatever is
    // present without claiming that there is a tree to lose.
    mirror_probe: ArcSwapOption<MirrorProbe>,
    // Serialize short mirror writes and their ETag updates and persistence, including per-key
    // rechecks after network work. Never hold this lock across a network call.
    apply_lock: Mutex<()>,
}

impl<C: ObjectStoreClient + ?Sized> fmt::Debug for ObjectContentStore<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ObjectContentStore").finish_non_exhaustive()
    }
}

impl<C: ObjectStoreClient + ?Sized> ObjectContentStore<C> {
    /// Counts store constructions across all client types for the local-only boot test.
    pub const CONSTRUCTIONS: &'static AtomicUsize = &CONSTRUCTIONS;

    /// Creates a store without listing the bucket, materializing the mirror or attesting to it.
    pub fn new(
        client: Arc<C>,
        io: Arc<ObjectIo>,
        mirror: Arc<LocalContentStore>,
        state: Arc<MirrorState>,
        options: ObjectContentStoreOptions,
    ) -> io::Result<Self> {
        let mirror_root = absolute_normalized(&options.mirror_root)?;
        Self::CONSTRUCTIONS.fetch_add(1, Ordering::Relaxed);
        Ok(Self {
            shared: Arc::new(SharedStore {
                client,
                io,
                mirror,
                state,
                binding: options.binding,
                rows_at_start: options.rows_at_start,
                key_prefix: options.key_prefix,
                mirror_root,
                ignore_rules: options.ignore_rules,
                atomics: options.atomics,
                fetch_byte_budget: options.fetch_byte_budget,
                fetch_parallelism: options.fetch_parallelism,
                poll_interval: options.poll_interval,
                is_dirty: options.is_dirty,
                generation: ArcSwapOption::empty(),
                mirror_probe: ArcSwapOption::empty(),
                apply_lock: Mutex::new(()),
            }),
        })
    }

    fn lock_apply(&self) -> ApplyGuard<'_> {
        let lock = self
            .shared
            .apply_lock
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        ApplyGuard {
            #[cfg(debug_assertions)]
            _marker: crate::object_io::ApplyLockMarker::enter(),
            _lock: lock,
        }
    }

    /// The served mirror adapter, for tests that seed or inspect the mirror. Git stages through
    /// [`Self::repo_relative_path`].
    #[doc(hidden)]
    pub fn mirror(&self) -> &Arc<LocalContentStore> {
        &self.shared.mirror
    }

    /// Identifies the bucket named by the durable binding latch.
    pub fn binding(&self) -> &RootBinding {
        &self.shared.binding
    }

    /// Checks the served tree. Before hydration a missing mirror is honest empty preview state.
    /// Afterwards a lost mirror must not make indexed pages disappear. A directory inode can be
    /// reused, so reject a blank mirror too when the latest LIST held pages. The live LIST lets a
    /// drained bucket become legitimately empty and covers pages first populated by a poll.
    #[must_use = "mirror availability determines whether a missing read can report no bytes"]
    pub fn available(&self) -> Result<bool, RootStoreError> {
        let probe = self.shared.mirror_probe.load();
        let Some(probe) = probe.as_ref() else {
            return Ok(true);
        };
        // The mirror is app-owned derived state that nobody intentionally empties. A blank mirror
        // is lost if the live LIST still has pages. Operators can empty a local root, so it stays available.
        let bucket_holds_pages = self
            .shared
            .generation
            .load()
            .as_ref()
            .is_some_and(|generation| !generation.listed.is_empty());
        Ok(probe(&self.shared.mirror_root)
            && !(bucket_holds_pages && is_blank(&self.shared.mirror_root)))
    }

    /// Scans only the mirror. Before hydration, a missing tree is empty with no walk authority.
    /// After hydration, a missing tree yields the local I/O failure so root-loss classification
    /// can skip it and carry the old snapshot forward.
    pub fn scan(&self) -> Result<ScanResult, RootStoreError> {
        if self.shared.mirror_probe.load().is_none() && !self.shared.mirror_root.is_dir() {
            return Ok(ScanResult {
                files: Vec::new(),
                folders: Vec::new(),
                issues: Vec::new(),
                complete: false,
            });
        }
        let mut scanned = self.shared.mirror.scan()?;
        // A complete walk is only one prerequisite for an absence proof. The index also
        // requires selected page bytes and passing binding and proof checks. An incomplete scan
        // still serves the files it did find and supplies no new retirement evidence.
        scanned.complete &= self.mirror_holds_generation()?;
        Ok(scanned)
    }

    fn mirror_holds_generation(&self) -> Result<bool, RootStoreError> {
        let current = self.shared.generation.load();
        let Some(current) = current.as_ref() else {
            return Ok(false);
        };
        for (path, entry) in &current.listed {
            // A directory, a stale ETag, or a missing file after a failed GET cannot witness bytes.
            if !self
                .mirror_has_raw(&entry.raw_relative)
                .map_err(|error| RootStoreError::Other(Box::new(error)))?
                || self.shared.state.etag_of(path).as_ref() != Some(&entry.etag)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The most recent complete bucket observation, if this store has made one.
    #[must_use]
    pub fn latest_manifest(&self) -> Option<ObjectManifest> {
        self.shared
            .generation
            .load()
            .as_ref()
            .map(|current| ObjectManifest {
                binding: current.binding.clone(),
                listed: current.listed.keys().cloned().collect(),
                rows_at_start: current.rows_at_start.clone(),
                binding_epoch: current.binding_epoch,
            })
    }

    /// Forgets old ETags before hydrating an untrusted binding. Equal opaque tokens from two
    /// buckets do not prove equal bytes. Refetch so the binding latch witnesses bytes from the
    /// new bucket, and invalidate paths through the same seam as ordinary mirror updates.
    pub fn rebind(&self) {
        let known = self.shared.state.snapshot();
        if known.is_empty() {
            return;
        }
        {
            let _apply = self.lock_apply();
            for path in known.keys() {
                self.shared.state.invalidate(path);
            }
            self.shared.state.persist();
        }
        tracing::warn!(
            "root binding {} is not TRUSTED: forgetting the recorded generation of all {} mirror file(s) so the next hydrate re-fetches every one of them FROM THIS BUCKET. A binding is witnessed with bytes we fetched from it, never with bytes we happen to still be holding",
            self.shared.binding.value(),
            known.len()
        );
    }

    /// Serves retained local bytes, even when the bucket cannot be reached.
    pub fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.shared.mirror.read(path)
    }

    /// Probes availability only on a miss. Use the hybrid's probe so an absent preview mirror
    /// reports no bytes. The durable index decides whether any page was deleted.
    pub fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        match self.read(path)? {
            Some(bytes) => Ok(StoreRead::Bytes(bytes)),
            None if self.available()? => Ok(StoreRead::NoBytes),
            None => Ok(StoreRead::RootDown),
        }
    }

    /// Lists immediate children from the mirror's current snapshot.
    pub fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        self.shared.mirror.list(dir)
    }

    /// Stats an entry through the local mirror.
    #[must_use]
    pub fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        self.shared.mirror.stat(path)
    }

    /// Closes the owned client at command exit or server shutdown. The mirror is plain files.
    pub fn close(&self) {
        self.shared.client.close();
    }

    /// Joins the shared I/O runtime after client close, on the synchronous lifecycle owner.
    /// Watchers and bundle recovery must finish before the transport is shut down.
    pub fn shutdown_io(&self) {
        self.shared.io.shutdown();
    }

    /// Reads the owned client's `(closed, idle)` state even when the opener erased its type.
    #[doc(hidden)]
    #[must_use]
    pub fn transport_state_for_test(&self) -> Option<(bool, bool)> {
        self.shared.client.transport_state_for_test()
    }

    /// Replaces the bucket object only if its bytes match the base hash and its ETag still matches.
    /// Callers retain the dirty mark when the bucket may have accepted the write.
    pub fn compare_and_swap_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> CasResult {
        let key = match self.admitted_key(path, false) {
            Ok(key) => key,
            Err(refusal) => {
                let reason = refusal.into_reason();
                tracing::warn!("Refusing save of '{path}': {reason}");
                return CasResult::unreadable(reason);
            }
        };
        let FetchedObject {
            bytes: current,
            etag,
        } = match self.resolve_cas_comparison(path, &key) {
            CasComparison::Ready(comparison) => comparison,
            CasComparison::Finished(outcome) => return outcome,
        };
        let current_hash = hasher(&current);
        if current_hash != base_hash {
            return CasResult::Mismatch {
                current_bytes: Some(current),
                current_hash: Some(current_hash),
            };
        }

        // Keep the conditional request outside the apply lock. Content writes have deadlines
        // and no cancellation input, and nothing in the Rust server interrupts threads.
        tracing::info!("CAS-writing content object: {path} ({} bytes)", bytes.len());
        let condition = PutCondition::IfMatch { etag: etag.clone() };
        match self.shared.io.run(self.shared.client.put(
            &key,
            bytes,
            condition,
            Some(MARKDOWN),
            None,
        )) {
            Ok(PutOutcome::Stored(stored)) => {
                self.finish_cas_write(path, &key, bytes, stored.etag, hasher)
            }
            Ok(PutOutcome::PreconditionFailed { .. }) => {
                // Both provider conflict statuses can mean another writer won. Read its bytes.
                self.read_back_after_precondition(path, &key, hasher)
            }
            Err(failure) if failure.is_definitive_pre_send() => {
                // No request bytes were sent, so the PUT could not have landed and needs no readback.
                CasResult::unreadable(failure.to_string())
            }
            Err(failure) => self.disambiguate_cas(path, &key, bytes, hasher, &etag, &failure),
        }
    }

    /// Creates a page if neither the mirror gates nor the bucket report an existing target.
    pub fn create_exclusive(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> CreateResult {
        self.heal_pending_unmirrored(path);
        let target = self.shared.mirror.on_disk_target(path);
        let gates = self.shared.mirror.gates();
        // The gates only inspect the mirror. A refusal sends no PUT and creates no directories.
        if let Some(reason) = gates.rejection_reason(path, &target) {
            tracing::warn!("Refusing create of '{path}': {reason}");
            return CreateResult::Rejected { reason };
        }
        if gates.resolve_parent(path).occupied_by_file
            || gates.nfc_equivalent_sibling_exists(&target)
        {
            return CreateResult::Exists { path: path.clone() };
        }
        tracing::info!("Creating content object: {path} ({} bytes)", bytes.len());
        self.exclusive_put(path, bytes, hasher, Some(MARKDOWN))
    }

    /// Creates a binary asset in an existing mirror folder after edit authorization.
    pub fn write_asset_exclusive(
        &self,
        _grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> CreateResult {
        self.heal_pending_unmirrored(path);
        let target = self.shared.mirror.on_disk_target(path);
        // A vanished folder is a missing upload target. Once the bucket has accepted the asset,
        // mirror apply may recreate a folder lost in the meantime so the mirror can converge.
        if !target.parent().is_some_and(Path::is_dir) {
            tracing::warn!(
                "Refusing asset write of '{path}': parent directory is absent or not a directory"
            );
            return CreateResult::ParentMissing;
        }
        let gates = self.shared.mirror.gates();
        if let Some(reason) = gates.rejection_reason(path, &target) {
            tracing::warn!("Refusing asset write of '{path}': {reason}");
            return CreateResult::Rejected { reason };
        }
        if gates.nfc_equivalent_sibling_exists(&target) {
            return CreateResult::Exists { path: path.clone() };
        }
        tracing::info!("Writing asset object: {path} ({} bytes)", bytes.len());
        // Arbitrary binary assets carry no Markdown content type.
        self.exclusive_put(path, bytes, hasher, None)
    }

    /// Writes Markdown last-writer-wins, reporting a failed mirror apply even after bucket durability.
    pub fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        let key = match self.admitted_key(path, true) {
            Ok(key) => key,
            Err(refusal) => {
                let reason = refusal.into_reason();
                tracing::warn!("Refusing write of '{path}': {reason}");
                return Err(RootStoreError::Other(Box::new(ObjectStoreException::new(
                    format!("write of '{path}' refused: {reason}"),
                ))));
            }
        };
        self.audit_head(path, &key);
        // Log intent before the PUT so an adopt run's intended writes are visible if it stops.
        tracing::info!("Writing content object: {path} ({} bytes)", bytes.len());
        let stored = self
            .put_unconditional_with_retry(&key, bytes)
            .map_err(|failure| {
                // Preserve the IO class for callers that re-probe root availability after IO.
                match failure {
                    ClientError::Connect(error) | ClientError::Transport(error) => {
                        RootStoreError::Io(error)
                    }
                    ClientError::Tls(_) => RootStoreError::Io(io::Error::other(failure)),
                    ClientError::Timeout(_) => {
                        RootStoreError::Io(io::Error::new(io::ErrorKind::TimedOut, failure))
                    }
                    other => RootStoreError::Other(Box::new(other)),
                }
            })?;
        // The shared apply invalidates and persists before trying single-key recovery and returning.
        if let Some(failure) = self.apply_confirmed_write(path, &key, bytes, stored.etag) {
            return Err(RootStoreError::Other(Box::new(ObjectStoreException::new(
                format!(
                    "write of '{path}' was durable at the bucket but the mirror write failed: {failure}"
                ),
            ))));
        }
        Ok(())
    }

    fn resolve_cas_comparison(&self, path: &TreePath, key: &str) -> CasComparison {
        if let Some(etag) = self.shared.state.etag_of(path) {
            // The cached bytes stand in for the bucket's only when the mirror file read is the key's
            // own spelling. ETags change with bytes, so a matching ETag already vouches for them;
            // this check is conservative and costs a GET where a folding volume serves a respelled
            // key from its old on-disk name.
            let own_spelling =
                self.shared.mirror.resolve_repo_relative_path(path) == self.raw_of(key);
            match own_spelling.then(|| self.shared.mirror.read(path)) {
                Some(Ok(Some(bytes))) => {
                    return CasComparison::Ready(FetchedObject { bytes, etag });
                }
                Some(Ok(None)) | None => (),
                Some(Err(failure)) => tracing::warn!(
                    error = ?failure,
                    "mirror read of '{path}' failed ({failure}); reading the bucket authority instead"
                ),
            }
            // An ETag over a missing or unreadable derived file is no evidence of bucket absence.
            self.shared.state.invalidate(path);
        }
        match self.shared.io.run(self.shared.client.get(key, None)) {
            Ok(Some(fetched)) => {
                // Even if healing fails, the comparison can safely use the bucket's bytes.
                self.heal_mirror(path, key, &fetched);
                CasComparison::Ready(fetched)
            }
            Ok(None) => CasComparison::Finished(CasResult::Deleted),
            // Without comparison bytes from either source, a PUT would be blind.
            Err(failure) => CasComparison::Finished(CasResult::unreadable(failure.to_string())),
        }
    }

    /// The mirror-relative path Git stages for `path`: the last scan's raw names where it saw
    /// them, otherwise the name the mirror's directory entry holds, or the key's spelling when
    /// none matches. A page written before the scan catches up then stages where its mirror write
    /// landed, even if the listing has since respelled its folder, and paths the scan has seen
    /// keep their history.
    pub fn repo_relative_path(&self, path: &TreePath) -> String {
        let key = self.key_of(path);
        // Dot paths are never bucket keys and the server spells them; reading their folders
        // here would cost discussion boot one read of the discussions folder per discussion.
        if path
            .segments()
            .iter()
            .any(|segment| segment.starts_with('.'))
        {
            return self.staged_spelling(path, &key);
        }
        let spelled: Vec<&str> = self.raw_of(&key).split('/').collect();
        let mirror_files = self.mirror_files();
        self.shared
            .mirror
            .resolve_repo_relative_path_or(path, |parent, unseen| {
                let wanted = *spelled.get(unseen.segments().len() - 1)?;
                Some(
                    mirror_files
                        .stored_spelling(parent, wanted)
                        .unwrap_or_else(|| wanted.to_owned()),
                )
            })
    }

    fn staged_spelling(&self, path: &TreePath, key: &str) -> String {
        let spelled: Vec<&str> = self.raw_of(key).split('/').collect();
        self.shared
            .mirror
            .resolve_repo_relative_path_or(path, |_, unseen| {
                spelled
                    .get(unseen.segments().len() - 1)
                    .map(|segment| (*segment).to_owned())
            })
    }

    fn key_of(&self, path: &TreePath) -> String {
        self.key_in(self.shared.generation.load().as_deref(), path)
    }

    /// Spells the bucket key the way `generation` does. A listed path keeps its key. Otherwise
    /// each folder takes its smallest listed spelling up to the first folder the listing lacks, and
    /// the rest keeps the mirror's raw names, or NFC for fresh segments.
    fn key_in(&self, generation: Option<&ObjectGeneration>, path: &TreePath) -> String {
        let resolved = self.shared.mirror.resolve_repo_relative_path(path);
        let relative = match generation {
            None => resolved,
            Some(generation) => match generation.listed.get(path) {
                Some(entry) => entry.raw_relative.clone(),
                None => {
                    let mut folders: Vec<_> =
                        std::iter::successors(path.parent(), TreePath::parent).collect();
                    folders.reverse();
                    let listed: Vec<&str> = folders
                        .iter()
                        .map_while(|folder| generation.spellings.get(folder)?.first())
                        .map(String::as_str)
                        .collect();
                    let skip = listed.len();
                    listed
                        .into_iter()
                        .chain(resolved.split('/').skip(skip))
                        .collect::<Vec<_>>()
                        .join("/")
                }
            },
        };
        format!("{}{relative}", self.shared.key_prefix)
    }

    /// The key a save or create may PUT, spelled and checked against one listing snapshot, before
    /// any request. An unlisted path is refused where its key would join a split or a file/folder
    /// conflict in the listing. Any key is refused where the mirror write would refuse it; that
    /// write checks again at apply time. It is also refused where the last scan spells the path
    /// another way, unless both spellings reach one entry, or one place for a missing one, as on a
    /// folding volume: reads and Git staging would name a spelling the write did not land at. The
    /// poll that fetches the new spelling and its scan clear the refusal. The poll keeps a page
    /// with an unconfirmed change at its old spelling, so only a restart clears that.
    fn admitted_key(&self, path: &TreePath, check_listing: bool) -> Result<String, KeyRefusal> {
        let generation = self.shared.generation.load();
        let generation = generation.as_deref();
        let key = self.key_in(generation, path);
        if check_listing
            && let Some(generation) = generation
            && !generation.listed.contains_key(path)
        {
            if generation.spellings.contains_key(path) {
                return Err(KeyRefusal::Folder(format!(
                    "the bucket holds '{path}' as a folder"
                )));
            }
            for folder in std::iter::successors(path.parent(), TreePath::parent) {
                if generation.listed.contains_key(&folder) {
                    return Err(KeyRefusal::Listing(format!(
                        "the bucket holds '{folder}' as a file"
                    )));
                }
                if generation
                    .spellings
                    .get(&folder)
                    .is_some_and(|known| known.len() > 1)
                {
                    return Err(KeyRefusal::Listing(format!(
                        "the bucket spells '{folder}' two ways; rename one, then restart"
                    )));
                }
            }
        }
        let files = self.mirror_files();
        let raw = self.raw_of(&key);
        files
            .check_contained(raw)
            .map_err(|refusal| KeyRefusal::Uncontained(refusal.to_string()))?;
        files
            .check_spelling(raw)
            .map_err(|refusal| KeyRefusal::Mirror(refusal.to_string()))?;
        let scanned = self.staged_spelling(path, &key);
        if scanned != raw && !files.names_one_entry(&scanned, raw) {
            return Err(KeyRefusal::Mirror(format!(
                "the last scan spells it '{scanned}' while the bucket spells it '{raw}'; retry after the next poll, or restart if the page has an unconfirmed change"
            )));
        }
        Ok(key)
    }

    /// Applies a confirmed bucket write to the mirror. On failure, returns the durable-write
    /// cause after invalidating the ETag and immediately trying to reconcile that key.
    #[must_use = "a confirmed write whose mirror apply failed must retain the dirty mark"]
    fn apply_confirmed_write(
        &self,
        path: &TreePath,
        key: &str,
        bytes: &[u8],
        etag: String,
    ) -> Option<String> {
        let failure = {
            let _apply = self.lock_apply();
            let result =
                Self::retry_mirror_write(|| self.write_mirror_raw(self.raw_of(key), bytes));
            if result.is_ok() {
                self.shared.state.record_confirmed(path.clone(), etag);
            } else {
                // An ETag for bytes the mirror never wrote could let a stale save overwrite the bucket.
                self.shared.state.invalidate(path);
            }
            self.shared.state.persist();
            result.err()?
        };
        let cause = format!("durable_but_unmirrored: {failure}");
        tracing::error!(
            error = ?failure,
            "{cause} - '{path}' landed at the bucket but the mirror write failed; reconciling now"
        );
        // Release the apply lock before fetching. Recovery should not wait for the next poll.
        self.reconcile_key(path, key);
        Some(cause)
    }

    fn reconcile_key(&self, path: &TreePath, key: &str) {
        match self.shared.io.run(self.shared.client.get(key, None)) {
            Ok(Some(fetched)) => self.heal_mirror(path, key, &fetched),
            Ok(None) => (),
            Err(failure) => tracing::warn!(
                error = ?failure,
                "single-key reconcile GET of '{path}' failed ({failure}); the poll will retry"
            ),
        }
    }

    fn heal_pending_unmirrored(&self, path: &TreePath) {
        // A recorded generation over a missing mirror is stale. Only that state needs a GET
        // before the gates. A write-ahead dirty mark also exists on every clean pipeline create.
        // If a durable write has no ETag entry, the exact-key conditional PUT finds it instead.
        // Only an external writer can add an unseen NFC-equivalent raw key. Polling reconciles
        // that spelling, and our dirty journal has no record of it.
        if self.shared.state.etag_of(path).is_none() {
            return;
        }
        match self.shared.mirror.read(path) {
            Ok(Some(_)) => return,
            Ok(None) => (),
            // An unreadable derived file also needs healing. Do not let its read failure escape
            // after the caller has marked the create dirty.
            Err(failure) => tracing::warn!(
                error = ?failure,
                "mirror read of '{path}' failed during create pre-check ({failure}); healing from the bucket"
            ),
        }
        self.reconcile_key(path, &self.key_of(path));
    }

    /// The key without the configured prefix: its raw spelling in the mirror.
    fn raw_of<'k>(&self, key: &'k str) -> &'k str {
        key.strip_prefix(self.shared.key_prefix.as_str())
            .unwrap_or(key)
    }

    /// Heals the mirror and its ETag from bytes fetched from the bucket.
    /// A failed heal invalidates the ETag and leaves the caller free to use the fetched bytes.
    /// A later poll, hydrate or write read-back can repair the mirror again.
    fn heal_mirror(&self, path: &TreePath, key: &str, fetched: &FetchedObject) {
        let _apply = self.lock_apply();
        match Self::retry_mirror_write(|| self.write_mirror_raw(self.raw_of(key), &fetched.bytes)) {
            Ok(()) => self
                .shared
                .state
                .record_confirmed(path.clone(), fetched.etag.clone()),
            Err(failure) => {
                self.shared.state.invalidate(path);
                tracing::warn!(
                    error = ?failure,
                    "mirror_heal_failed: '{path}' could not be healed from the bucket ({failure})"
                );
            }
        }
        self.shared.state.persist();
    }

    fn read_back_after_precondition(
        &self,
        path: &TreePath,
        key: &str,
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> CasResult {
        match self.shared.io.run(self.shared.client.get(key, None)) {
            Ok(Some(fetched)) => self.cas_mismatch_from_bucket(path, key, fetched, hasher),
            Ok(None) => CasResult::Deleted,
            // A failed read cannot change the fact that the precondition refused the write.
            Err(failure) => CasResult::unreadable(failure.to_string()),
        }
    }

    fn disambiguate_cas(
        &self,
        path: &TreePath,
        key: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
        prior_etag: &str,
        failure: &ClientError,
    ) -> CasResult {
        match self.read_cas_authority(path, failure, self.shared.client.head(key)) {
            // The original ETag survived, so the write did not land.
            CasAuthorityRead::Found(stat) if stat.etag == prior_etag => {
                CasResult::unreadable(failure.to_string())
            }
            CasAuthorityRead::Found(_) => {
                self.read_back_ambiguous_cas(path, key, bytes, hasher, failure)
            }
            CasAuthorityRead::Deleted => CasResult::Deleted,
            CasAuthorityRead::Failed(outcome) => outcome,
        }
    }

    fn read_back_ambiguous_cas(
        &self,
        path: &TreePath,
        key: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
        failure: &ClientError,
    ) -> CasResult {
        match self.read_cas_authority(path, failure, self.shared.client.get(key, None)) {
            CasAuthorityRead::Found(fetched) if hasher(&fetched.bytes) == hasher(bytes) => {
                // Our PUT reached the bucket. Still use the normal guarded mirror apply.
                self.finish_cas_write(path, key, bytes, fetched.etag, hasher)
            }
            CasAuthorityRead::Found(fetched) => {
                self.cas_mismatch_from_bucket(path, key, fetched, hasher)
            }
            CasAuthorityRead::Deleted => CasResult::Deleted,
            CasAuthorityRead::Failed(outcome) => outcome,
        }
    }

    fn read_cas_authority<T>(
        &self,
        path: &TreePath,
        put_failure: &ClientError,
        read: impl Future<Output = Result<Option<T>, ClientError>>,
    ) -> CasAuthorityRead<T> {
        match self.shared.io.run(read) {
            Ok(Some(value)) => CasAuthorityRead::Found(value),
            Ok(None) => CasAuthorityRead::Deleted,
            Err(read_failure) => CasAuthorityRead::Failed(Self::outcome_unknown(
                path,
                put_failure,
                &read_failure,
                |cause, target_mutated| CasResult::Unreadable {
                    cause,
                    target_mutated,
                },
            )),
        }
    }

    fn cas_mismatch_from_bucket(
        &self,
        path: &TreePath,
        key: &str,
        fetched: FetchedObject,
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> CasResult {
        self.heal_mirror(path, key, &fetched);
        CasResult::Mismatch {
            current_hash: Some(hasher(&fetched.bytes)),
            current_bytes: Some(fetched.bytes),
        }
    }

    fn finish_cas_write(
        &self,
        path: &TreePath,
        key: &str,
        bytes: &[u8],
        etag: String,
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> CasResult {
        match self.apply_confirmed_write(path, key, bytes, etag) {
            None => CasResult::Written {
                new_hash: hasher(bytes),
            },
            Some(cause) => CasResult::Unreadable {
                cause,
                target_mutated: true,
            },
        }
    }

    fn exclusive_put(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
        content_type: Option<&str>,
    ) -> CreateResult {
        let key = match self.admitted_key(path, true) {
            Ok(key) => key,
            Err(refusal) => {
                tracing::warn!("Refusing create of '{path}': {}", refusal.reason());
                return refusal.into_create_result(path);
            }
        };
        // The gates looked under the scan's spelling. The write lands at the key's.
        match self.mirror_files().holds_any_spelling(self.raw_of(&key)) {
            Ok(false) => {}
            Ok(true) => return CreateResult::Exists { path: path.clone() },
            Err(error) => {
                return CreateResult::unreadable(format!(
                    "could not check the mirror for '{path}': {error}"
                ));
            }
        }
        // The network calls use the deadline-bound runtime outside the apply lock. These writes
        // take no cancellation input, and nothing in the Rust server interrupts threads.
        match self.shared.io.run(self.shared.client.put(
            &key,
            bytes,
            PutCondition::IfAbsent,
            content_type,
            None,
        )) {
            Ok(PutOutcome::Stored(stored)) => {
                self.finish_create(path, &key, bytes, stored.etag, hasher)
            }
            Ok(PutOutcome::PreconditionFailed { .. }) => {
                self.exists_after_refused_create(path, &key)
            }
            Err(failure) if failure.is_definitive_pre_send() => {
                CreateResult::unreadable(failure.to_string())
            }
            Err(failure) => self.disambiguate_create(path, &key, bytes, hasher, &failure),
        }
    }

    fn exists_after_refused_create(&self, path: &TreePath, key: &str) -> CreateResult {
        // A writer may have won before the mirror saw the file. Heal that generation if needed
        // and report the requested path, as the local create does.
        if !self
            .shared
            .mirror
            .gates()
            .nfc_equivalent_sibling_exists(&self.shared.mirror.on_disk_target(path))
        {
            match self.shared.io.run(self.shared.client.get(key, None)) {
                Ok(Some(fetched)) => self.heal_mirror(path, key, &fetched),
                Ok(None) => (),
                Err(failure) => tracing::warn!(
                    error = ?failure,
                    "post-conflict GET-heal of '{path}' failed ({failure}); the poll will retry"
                ),
            }
        }
        CreateResult::Exists { path: path.clone() }
    }

    fn disambiguate_create(
        &self,
        path: &TreePath,
        key: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
        failure: &ClientError,
    ) -> CreateResult {
        // Repeating a conditional PUT could misreport our own successful create as a conflict.
        // Read the authority once to distinguish our generation from absence or a competing write.
        match self.shared.io.run(self.shared.client.get(key, None)) {
            Ok(Some(fetched)) if hasher(&fetched.bytes) == hasher(bytes) => {
                self.finish_create(path, key, bytes, fetched.etag, hasher)
            }
            Ok(Some(fetched)) => {
                self.heal_mirror(path, key, &fetched);
                CreateResult::Exists { path: path.clone() }
            }
            // The bucket has no object, so nothing landed.
            Ok(None) => CreateResult::unreadable(failure.to_string()),
            Err(read_failure) => {
                Self::outcome_unknown(path, failure, &read_failure, |cause, target_mutated| {
                    CreateResult::Unreadable {
                        cause,
                        target_mutated,
                    }
                })
            }
        }
    }

    fn finish_create(
        &self,
        path: &TreePath,
        key: &str,
        bytes: &[u8],
        etag: String,
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> CreateResult {
        match self.apply_confirmed_write(path, key, bytes, etag) {
            None => CreateResult::Created {
                new_hash: hasher(bytes),
            },
            Some(cause) => CreateResult::Unreadable {
                cause,
                target_mutated: true,
            },
        }
    }

    fn audit_head(&self, path: &TreePath, key: &str) {
        // The HEAD is observational. Absence, a different ETag or a transport failure never gates
        // the last-writer-wins PUT.
        let prior = self.shared.state.etag_of(path);
        match self.shared.io.run(self.shared.client.head(key)) {
            Ok(None) => tracing::debug!(
                "write audit: '{path}' is absent at the bucket; proceeding (last-writer-wins)"
            ),
            Ok(Some(stat)) => {
                if let Some(prior) = prior.filter(|etag| etag != &stat.etag) {
                    tracing::warn!(
                        "write audit: '{path}' drifted at the bucket (etag {} != recorded {prior}); proceeding (last-writer-wins)",
                        stat.etag
                    );
                }
            }
            Err(failure) => tracing::debug!(
                error = ?failure,
                "write audit HEAD for '{path}' failed ({failure}); proceeding (the audit never gates)"
            ),
        }
    }

    fn put_unconditional_with_retry(&self, key: &str, bytes: &[u8]) -> Result<Stored, ClientError> {
        // This path writes only pages. If it gains non-page callers, derive the type for their
        // inputs instead of treating them as Markdown. Assets use the separate binary path.
        let put = || match self.shared.io.run(self.shared.client.put(
            key,
            bytes,
            PutCondition::None,
            Some(MARKDOWN),
            None,
        ))? {
            PutOutcome::Stored(stored) => Ok(stored),
            PutOutcome::PreconditionFailed { status } => Err(ObjectStoreException::new(format!(
                "unconditional PUT of '{key}' reported precondition status {status}"
            ))
            .into()),
        };
        match put() {
            Ok(stored) => Ok(stored),
            Err(failure) => {
                tracing::warn!(
                    error = ?failure,
                    "unconditional PUT of '{key}' failed ({failure}); retrying once (idempotent)"
                );
                // Both attempts send the same bytes with no precondition.
                put()
            }
        }
    }

    /// Builds a typed write failure when readback cannot determine whether a PUT landed.
    fn outcome_unknown<T>(
        path: &TreePath,
        put_failure: &ClientError,
        read_failure: &ClientError,
        wrap: impl FnOnce(String, bool) -> T,
    ) -> T {
        let cause = format!("outcome_unknown: {read_failure}");
        tracing::error!(
            put_error = ?put_failure,
            read_error = ?read_failure,
            "{cause} - '{path}' PUT failed ({put_failure}) and the read-back also failed; \
             mark retained, recovery is hydrate-then-reconcile"
        );
        // The write may already be durable, so the pipeline must retain its recovery mark.
        wrap(cause, true)
    }

    /// Starts an interval-driven watch on a named worker. Close its handle before the transport.
    ///
    /// Poll faults retry on the next tick, so they do not signal root failure. Every tick requests
    /// the whole bucket and has no watcher registrations to lose. A poll cannot witness a rebind
    /// between ticks, so it reports no observation breaks and earns no observation epoch.
    pub fn watch(&self, callbacks: WatchCallbacks) -> Result<ObjectWatchHandle, RootStoreError>
    where
        C: 'static,
    {
        let stop = Arc::new(PollStop::default());
        let worker_stop = Arc::clone(&stop);
        let worker_lifetime = Arc::new(());
        let lifetime = Arc::downgrade(&worker_lifetime);
        let store = Self {
            shared: Arc::clone(&self.shared),
        };
        let worker = thread::Builder::new()
            .name("plainbase-object-poll".into())
            .spawn(move || {
                let _lifetime = worker_lifetime;
                while !worker_stop.wait(store.shared.poll_interval) {
                    // Contain failures only at the cycle boundary. Local apply is recoverable
                    // after unwind, and a scheduler fault must leave later ticks running.
                    let cycle = catch_unwind(AssertUnwindSafe(|| {
                        store.poll_once_cancellable(&worker_stop.token, &callbacks.on_change)
                    }));
                    match cycle {
                        Ok(Ok(())) => {}
                        Ok(Err(failure)) => warn_poll_cycle_failure(&failure),
                        Err(payload) => {
                            let failure = payload
                                .downcast_ref::<&str>()
                                .copied()
                                .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                                .unwrap_or("failure");
                            tracing::warn!(
                                "object poll cycle failed ({failure}); retrying next cycle"
                            );
                        }
                    }
                }
            })
            .map_err(RootStoreError::Io)?;
        Ok(ObjectWatchHandle {
            stop,
            worker_id: worker.thread().id(),
            worker: Mutex::new(Some(worker)),
            worker_lifetime: lifetime,
        })
    }

    /// Reconciles one complete bucket LIST with the mirror and delivers batched changes.
    pub fn poll_once(
        &self,
        on_change: impl FnMut(&TreePath) -> WatchCallbackResult,
    ) -> Result<(), ObjectPollError>
    where
        C: 'static,
    {
        self.poll_once_cancellable(&CancellationToken::new(), on_change)
    }

    fn poll_once_cancellable(
        &self,
        stop: &CancellationToken,
        mut on_change: impl FnMut(&TreePath) -> WatchCallbackResult,
    ) -> Result<(), ObjectPollError>
    where
        C: 'static,
    {
        let before = self.shared.state.snapshot();
        // Publish the complete LIST before any GET. A failed or cancelled page leaves the
        // previous observation standing so partial evidence cannot authorize retirement.
        let generation = match self.list_generation(|prefix, page| {
            self.shared
                .io
                .run_cancellable(stop, self.shared.client.list(prefix, page, None))
                .map_err(|_| ClientError::Cancelled)?
        }) {
            Ok(generation) => generation,
            Err(failure) => {
                tracing::warn!(
                    causes = %poll_failure_sources(&failure),
                    "poll LIST failed ({failure}); nothing mutated, retrying next cycle"
                );
                return Ok(());
            }
        };
        let listed = &generation.listed;
        let mut pending = Vec::new();
        // One warning per blocking mirror entry, or per blocker kind and folder, per cycle: the
        // first key it blocks, its message, and how many.
        let mut blocked: IndexMap<(&str, String), (&TreePath, String, usize)> = IndexMap::new();
        for (path, entry) in listed {
            // The mirror is derived state. A deleted file must be restored even if its
            // ETag stayed the same, or a rebuild could lose the page's checkpoint.
            if before.get(path) == Some(&entry.etag) && self.mirror_has_raw(&entry.raw_relative)? {
                continue;
            }
            // The mirror write would refuse a key it cannot contain or that the mirror already
            // spells another way, so skip its GET. Containment comes first, so the spelling check
            // never reads through a link. An IO error skips just this key: the poll has no IO
            // failure.
            let files = self.mirror_files();
            let raw = entry.raw_relative.as_str();
            let folder = raw.rsplit_once('/').map_or("", |(folder, _)| folder);
            let (blocker, message) = match files
                .check_contained(raw)
                .map(|()| files.other_spelling(raw))
            {
                Ok(Ok(None)) => {
                    pending.push((path.clone(), entry.clone()));
                    continue;
                }
                Err(refusal) => (
                    (
                        "contained",
                        files.linked_parent(raw).unwrap_or(folder).to_owned(),
                    ),
                    refusal.to_string(),
                ),
                Ok(Ok(Some(existing))) => {
                    let existing = existing.display().to_string();
                    let message = format!("the mirror spells it '{existing}'");
                    (("spelled", existing), message)
                }
                Ok(Err(error)) => (
                    ("unchecked", folder.to_owned()),
                    format!("its mirror spelling could not be checked ({error})"),
                ),
            };
            let _apply = self.lock_apply();
            if self.shared.state.etag_of(path).as_ref() == before.get(path) {
                self.shared.state.invalidate(path);
            }
            blocked.entry(blocker).or_insert((path, message, 0)).2 += 1;
        }
        for (first, message, count) in blocked.into_values() {
            tracing::warn!(
                "poll skipped {count} key(s), starting with '{first}': {message}; retrying next cycle"
            );
        }

        let mut events = Vec::new();
        while !pending.is_empty() {
            let mut deferred = Vec::new();
            // A bulk restore may change the whole bucket. Fetch sequentially in bounded
            // chunks, and revisit tails deferred by actual bytes within this same cycle.
            for chunk in pack_for_fetch(pending, FETCH_BYTE_BUDGET, FETCH_CHUNK) {
                let fetched = self.fetch_chunk_bounded(
                    chunk,
                    1,
                    self.shared.fetch_byte_budget,
                    Some(stop),
                    |path, failure| {
                        tracing::warn!(
                            causes = %poll_failure_sources(&failure),
                            "poll GET of '{path}' failed ({failure}); retrying next cycle"
                        );
                    },
                );
                let outcomes = match fetched {
                    Ok(outcomes) => outcomes,
                    // The complete LIST and earlier applies stand. Abandon the rest of this
                    // cycle before deleting, persisting or delivering its accumulated changes.
                    Err(failure @ ChunkFetchError::Cancelled(_)) => {
                        if !stop.is_cancelled() {
                            warn_poll_cycle_failure(&failure);
                        }
                        return Ok(());
                    }
                    Err(failure) => return Err(failure.into()),
                };
                for outcome in outcomes {
                    match outcome {
                        ChunkFetchOutcome::Fetched { entry, body } => {
                            if let Some(path) = self.apply_polled_body(entry, body, &before)? {
                                events.push(path);
                            }
                        }
                        ChunkFetchOutcome::Deferred { entry } => deferred.push(entry),
                        // A 404 in the LIST-to-GET window leaves the old ETag alone. A later
                        // LIST reconciles it. Failed GETs already warned on the I/O worker.
                        ChunkFetchOutcome::Absent { .. } | ChunkFetchOutcome::Failed { .. } => {}
                    }
                }
            }
            pending = deferred;
        }

        // Visit recorded keys first, then eligible orphaned mirror files and sidecars in
        // scan order. The mirror walk excludes hidden and ignored paths.
        let mut candidates: IndexSet<_> = before.keys().cloned().collect();
        candidates.extend(self.mirror_files().paths(self.scan()?, false)?);
        let is_dirty = self.shared.is_dirty.as_ref();
        for path in candidates {
            if listed.contains_key(&path) {
                continue;
            }
            let _apply = self.lock_apply();
            if is_dirty(&path)? || self.shared.state.etag_of(&path).as_ref() != before.get(&path) {
                continue;
            }
            // Keep state and withhold the event while a failed delete still serves stale bytes.
            if self.delete_mirror_file(&path) {
                self.shared.state.invalidate(&path);
                events.push(path);
            }
        }

        {
            let _apply = self.lock_apply();
            // Poll flushes once per cycle. MirrorState logs a failed flush and keeps memory.
            self.shared.state.persist();
        }
        // The scheduler can call back into the store. Deliver only after releasing the lock.
        if events.len() >= OVERFLOW_THRESHOLD {
            on_change(&<dyn ContentStore>::overflow()).map_err(ObjectPollError::Callback)?;
        } else {
            for path in events {
                on_change(&path).map_err(ObjectPollError::Callback)?;
            }
        }
        Ok(())
    }

    fn apply_polled_body(
        &self,
        (path, entry): (TreePath, MirrorListedEntry),
        body: FetchedObject,
        before: &IndexMap<TreePath, String>,
    ) -> Result<Option<TreePath>, StoreError> {
        let _apply = self.lock_apply();
        // A writer or healer may have advanced the ETag while GET was in flight. Look up
        // this path's dirty mark under the same lock, since it too can arrive after LIST.
        // A dirty page keeps its local bytes under any spelling, since the write's sweep would
        // remove an equivalent one. With no such file there are none to keep: apply, and the
        // pipeline or the boot reconcile still owns the mark. A failed check keeps them too.
        if self.shared.state.etag_of(&path).as_ref() != before.get(&path)
            || ((self.shared.is_dirty)(&path)?
                && self
                    .mirror_files()
                    .holds_any_spelling(&entry.raw_relative)
                    .unwrap_or(true))
        {
            return Ok(None);
        }
        match Self::retry_mirror_write(|| self.write_mirror_raw(&entry.raw_relative, &body.bytes)) {
            Ok(()) => {
                self.shared.state.record_confirmed(path.clone(), body.etag);
                Ok(Some(path))
            }
            Err(failure) => {
                // Invalidate so the next cycle refetches this key. Other keys can still apply.
                self.shared.state.invalidate(&path);
                tracing::warn!(
                    causes = %poll_failure_sources(&failure),
                    "mirror_apply_failed: poll apply of '{path}' failed ({failure}); retrying next cycle"
                );
                Ok(None)
            }
        }
    }

    /// Materializes the bucket mirror while the caller holds the data directory lock at boot.
    /// The first LIST doubles as the credential and transport self-check. A failed check refuses
    /// boot, with no degraded boot or trust-all retry. Restore uses strict hydration so history
    /// reconciliation cannot mistake missing mirror bytes for deletions.
    /// Read the live dirty journal once, just before the first mirror deletion.
    pub fn hydrate(
        &self,
        strict: bool,
        dirty_paths: impl FnOnce() -> Result<IndexSet<TreePath>, StoreError>,
    ) -> Result<(), ObjectHydrateError>
    where
        C: 'static,
    {
        // Keep directory creation out of construction so preview never creates a mirror.
        fs::create_dir_all(&self.shared.mirror_root)
            .map_err(|source| mirror_directory_failure(&self.shared.mirror_root, source))?;
        warn_if_mirror_folds_case(&self.shared.mirror_root);
        // Each hydrate binds liveness to the tree it is about to fill.
        self.shared
            .mirror_probe
            .store(Some(Arc::new(Box::new(root_liveness_probe(
                &self.shared.mirror_root,
                || {},
            )))));
        let mut before = self.shared.state.snapshot();
        let generation = self
            .list_generation(|prefix, token| {
                self.shared
                    .io
                    .run(self.shared.client.list(prefix, token, None))
            })
            .map_err(|failure| ObjectHydrateError::List(self.boot_refusal(failure)))?;
        let listed = &generation.listed;
        // Either spelling could serve the other's bytes, and no mirror can hold both on a
        // folding volume. Refuse before any GET or mirror write.
        if let Some(split) = &generation.split {
            let prefix = &self.shared.key_prefix;
            return Err(ObjectHydrateError::Twins(ObjectStoreException::new(
                format!(
                    "the bucket spells '{}' two ways ('{prefix}{}', '{prefix}{}') for different files; rename one of them, then start again",
                    split.path, split.keys.0, split.keys.1
                ),
            )));
        }
        let dirty = dirty_paths()?;
        // Drop the spellings of a twin the listing does not use, keeping the one it spells
        // exactly, and every entry of the wrong kind, so the listed paths at or under it refetch
        // below. Only a strict boot refuses a dirty file in the kept spelling; an ordinary boot
        // keeps it, as it would with no twin.
        let mirror_files = self.mirror_files();
        let TwinScan {
            groups: twins,
            unread,
        } = mirror_files
            .find_twin_spellings(listed, &dirty, strict)
            .map_err(ObjectHydrateError::Twins)?;
        // Retire every record under a group, a kept spelling's included, since a kept file may
        // carry the other spelling's ETag, and refuse unless the state file records that, before
        // deleting anything. A survivor of a failed deletion then refetches instead of keeping
        // its ETag, and the orphan sweep never visits a record whose file the drop removed.
        let dropped: Vec<_> = twins
            .iter()
            .filter_map(|group| TreePath::of(group.path()))
            .collect();
        if !dropped.is_empty() {
            let covered = |path: &TreePath| {
                dropped
                    .iter()
                    .any(|group| path.segments().starts_with(group.segments()))
            };
            before.retain(|path, _| !covered(path));
            self.shared.state.invalidate_where(covered);
            self.shared.state.try_persist().map_err(|error| {
                ObjectHydrateError::Twins(ObjectStoreException::new(format!(
                    "could not record that '{}' must be fetched again before dropping its mirror entries ({error}); fix the state directory, then start again",
                    dropped[0]
                )))
            })?;
        }
        mirror_files
            .drop_twin_spellings(&twins)
            .map_err(ObjectHydrateError::Twins)?;

        // The mirror is deletable derived state. A surviving ETag cannot vouch for a missing
        // file, so refetch it even when the bucket generation hasn't changed.
        let mut pending = Vec::new();
        for (path, entry) in listed {
            if before.get(path) != Some(&entry.etag) || !self.mirror_has_raw(&entry.raw_relative)? {
                pending.push((path.clone(), entry.clone()));
            }
        }
        let changed = pending.len();
        let mut healed = 0;
        while !pending.is_empty() {
            let mut deferred = Vec::new();
            for chunk in pack_for_fetch(pending, FETCH_BYTE_BUDGET, FETCH_CHUNK) {
                // Boot owns the data directory lock and needs no apply lock. Apply the chunk
                // only after all its bounded-parallel GETs finish.
                let outcomes = self.fetch_chunk_bounded(
                    chunk,
                    self.shared.fetch_parallelism,
                    self.shared.fetch_byte_budget,
                    None,
                    |path, failure| {
                        tracing::warn!(
                            "hydrate GET of '{path}' failed ({failure}); invalidating so a later poll re-detects"
                        );
                    },
                )?;
                healed += self
                    .apply_hydrated_chunk(outcomes, strict, &mut deferred)
                    .map_err(ObjectHydrateError::Strict)?;
                self.shared.state.persist();
            }
            // Only budget deferrals return. Each pass attempts at least its first key and
            // every failure or 404 is terminal for this hydrate, so the worklist shrinks.
            pending = deferred;
        }

        // Keep the first occurrence from the state snapshot, which holds no record under a
        // dropped entry, then visit orphaned mirror files and sidecars even if their state
        // entries were lost.
        let mut candidates: IndexSet<_> = before.into_keys().collect();
        let walk_failure = |error| match error {
            RootStoreError::IncompleteScan => {
                ObjectHydrateError::Strict(ObjectStoreException::new(
                    "strict hydrate (restore path): the orphan sweep requires a complete mirror scan",
                ))
            }
            error => ObjectHydrateError::MirrorWalk(error),
        };
        let scanned = self.scan().map_err(walk_failure)?;
        // A group here sits in a folder the check above could not read but the walk could: a
        // collision, or a lone spelling or entry of the wrong kind only a reread of those folders
        // finds. Refuse rather than sweep around it; the next boot drops it.
        let late = scanned
            .issues
            .iter()
            .map(|issue| match issue {
                ScanIssue::PathCollision { path, .. } => path.to_string(),
            })
            .chain(mirror_files.twin_spellings_in(listed, &unread))
            .next();
        if let Some(path) = late {
            return Err(ObjectHydrateError::Twins(ObjectStoreException::new(
                format!(
                    "the mirror holds a stale entry at '{path}' in a folder hydrate could not read before; start again to remove it"
                ),
            )));
        }
        let orphan_paths = self
            .mirror_files()
            .paths(scanned, strict)
            .map_err(walk_failure)?;
        candidates.extend(orphan_paths);
        for path in candidates {
            // The write-ahead mark precedes the bucket write, so a live dirty mark protects a
            // file whose durable write may not be visible to this LIST yet.
            if listed.contains_key(&path) || dirty.contains(&path) {
                continue;
            }
            // A record from when this path was a file, now a real folder the listing fills: the
            // fetch above may just have created it. Forget the record and keep the folder.
            if generation.spellings.contains_key(&path) && mirror_files.holds_folder(&path) {
                self.shared.state.invalidate(&path);
                continue;
            }
            if self.delete_mirror_file(&path) {
                self.shared.state.invalidate(&path);
            } else if strict {
                // The scan serves every mirror file, so a survivor would be served as if the bucket held it.
                return Err(ObjectHydrateError::Strict(ObjectStoreException::new(
                    format!(
                        "strict hydrate (restore path): deleting bucket-absent mirror file '{path}' failed; \
                     the mirror would be incomplete for the boot reconcile"
                    ),
                )));
            }
        }
        self.shared.state.persist();

        // A scan checks the live files and ETags against the latest LIST. A flag set here
        // would go stale after a poll heals a key or a mirror file disappears at runtime.
        // Budget deferrals retry within this hydrate. The unhealed count reports keys that
        // still need the operator's attention after all passes finish.
        let unhealed = changed - healed;
        let listed_count = listed.len();
        tracing::info!(
            "hydrated mirror from the bucket: {listed_count} object(s), {healed} fetched, {unhealed} unhealed"
        );
        if unhealed > 0 {
            tracing::warn!(
                "{unhealed} object(s) could not be hydrated into the mirror; readable mirror pages remain available \
                 and the poll keeps retrying. An incomplete mirror scan cannot authorize new OBJECT_LIST retirements; \
                 search may still remove rows for previously committed retirements"
            );
        }
        Ok(())
    }

    fn apply_hydrated_chunk(
        &self,
        outcomes: Vec<ChunkFetchOutcome<TreePath>>,
        strict: bool,
        deferred: &mut Vec<(TreePath, MirrorListedEntry)>,
    ) -> Result<usize, ObjectStoreException> {
        let mut healed = 0;
        for outcome in outcomes {
            match outcome {
                // Retry a budget deferral in the next pass even in strict mode. Aborting here
                // would make every boot fail against a provider that understates object sizes.
                ChunkFetchOutcome::Deferred { entry } => deferred.push(entry),
                ChunkFetchOutcome::Absent { key } | ChunkFetchOutcome::Failed { key } => {
                    if strict {
                        return Err(ObjectStoreException::new(format!(
                            "strict hydrate (restore path): GET of '{key}' failed or 404'd while listed; \
                             the mirror would be incomplete for the boot reconcile"
                        )));
                    }
                    // Retaining a matching old ETag could stop a later poll from retrying the key.
                    self.shared.state.invalidate(&key);
                }
                ChunkFetchOutcome::Fetched { entry, body } => {
                    healed += usize::from(self.apply_hydrated_body(entry, body, strict)?);
                }
            }
        }
        Ok(healed)
    }

    fn apply_hydrated_body(
        &self,
        (path, entry): (TreePath, MirrorListedEntry),
        body: FetchedObject,
        strict: bool,
    ) -> Result<bool, ObjectStoreException> {
        // Writes reach the bucket first, so applying its bytes cannot lose a durable edit.
        // A mark for a write that never landed will drift-skip when reconciled.
        let result =
            Self::retry_mirror_write(|| self.write_mirror_raw(&entry.raw_relative, &body.bytes));
        match result {
            Ok(()) => {
                self.shared.state.record_confirmed(path, body.etag);
                Ok(true)
            }
            Err(failure) if strict => Err(ObjectStoreException::new(format!(
                "strict hydrate (restore path): mirror write of '{path}' failed after a successful \
                 GET ({failure}); the mirror would be incomplete for the boot reconcile"
            ))),
            Err(failure) => {
                // The bucket stays authoritative. Invalidate so its durable bytes get another
                // chance to reach the mirror, without refusing the rest of a warm hydrate.
                tracing::warn!(
                    "mirror_hydrate_failed: '{path}' could not be applied ({failure}); the poll will retry"
                );
                self.shared.state.invalidate(&path);
                Ok(false)
            }
        }
    }

    fn retry_mirror_write<E>(mut write: impl FnMut() -> Result<(), E>) -> Result<(), E> {
        // Retry ordinary failures once. A panic must escape instead of looking like bad I/O.
        write().or_else(|_| write())
    }

    fn list_generation(
        &self,
        list_page: impl FnMut(&str, Option<&str>) -> Result<Listing, ClientError>,
    ) -> Result<Arc<ObjectGeneration>, ObjectListError> {
        // The lister captures the durable boundary before the first page. Publish only after
        // all pages succeed, so a failed later page cannot replace the prior observation.
        let generation = Arc::new(self.list_bucket(list_page)?);
        let previous = self.shared.generation.swap(Some(Arc::clone(&generation)));
        // Warn once per split, not on every poll that lists it again.
        if let Some(split) = &generation.split
            && previous
                .and_then(|previous| previous.split.clone())
                .as_ref()
                != Some(split)
        {
            let prefix = &self.shared.key_prefix;
            tracing::warn!(
                "bucket spells '{}' two ways ('{prefix}{}', '{prefix}{}') for different files; the next start will refuse until one spelling is renamed",
                split.path,
                split.keys.0,
                split.keys.1
            );
        }
        Ok(generation)
    }

    fn write_mirror_raw(&self, raw_relative: &str, bytes: &[u8]) -> Result<(), MirrorWriteError> {
        self.mirror_files().write_raw(raw_relative, bytes)
    }

    #[must_use = "retain the recorded ETag when the mirror file could not be removed"]
    fn delete_mirror_file(&self, path: &TreePath) -> bool {
        self.mirror_files().delete(path)
    }

    /// Gives LIST and the pre-hydrate history-bundle GET the same actionable boot refusal.
    /// Keep the original cause for the caller that logs the failure.
    pub fn boot_refusal(
        &self,
        failure: impl Error + Send + Sync + 'static,
    ) -> ObjectStoreException {
        let causes = std::iter::successors(Some(&failure as &(dyn Error + 'static)), |&cause| {
            // A transparent LIST error delegates source() past the client error that carries
            // the transport classification. Visit that typed error explicitly.
            if let Some(ObjectListError::Client(client)) = cause.downcast_ref::<ObjectListError>() {
                Some(client as &(dyn Error + 'static))
            } else {
                cause.source()
            }
        });
        let mut clients = causes.filter_map(|cause| cause.downcast_ref::<ClientError>());
        let message = if clients
            .clone()
            .any(|error| matches!(error, ClientError::Tls(_)))
        {
            format!(
                "object storage TLS self-check failed against the configured endpoint: {failure}. \
                 Fix the endpoint or the CA trust of this host; never disable certificate validation to fix this."
            )
        } else if let Some(client) = clients.find(|error| error.is_definitive_pre_send()) {
            let mut cause = failure.to_string();
            if let ClientError::Connect(error) = client {
                strip_os_error_suffix(&mut cause, error);
            }
            format!(
                "object storage endpoint is unreachable: {cause}. \
                 Check storage.object.endpoint and network reachability; object-mode boot requires the bucket."
            )
        } else {
            format!(
                "object storage self-check failed: {failure}. \
                 Check the endpoint, bucket, credentials, and this host's clock (SigV4); \
                 never disable certificate validation to fix this."
            )
        };
        ObjectStoreException::with_source(message, failure)
    }

    /// Borrows the file operations shared by scan, hydration and polling.
    fn mirror_files(&self) -> ObjectMirrorFiles<'_> {
        ObjectMirrorFiles::new(
            &self.shared.mirror_root,
            &self.shared.mirror,
            &self.shared.ignore_rules,
            &*self.shared.atomics,
        )
    }

    /// Captures a complete bucket generation for the caller to publish. The caller supplies the
    /// page bridge so a poll can cancel an in-flight request independently of boot hydration.
    pub fn list_bucket(
        &self,
        list_page: impl FnMut(&str, Option<&str>) -> Result<Listing, ClientError>,
    ) -> Result<ObjectGeneration, ObjectListError> {
        let files = self.mirror_files();
        ObjectBucketLister::new(&self.shared.key_prefix, &self.shared.binding, &files)
            .list_generation(&*self.shared.rows_at_start, list_page)
    }

    /// Fetches a chunk for hydrate or poll, using the raw LIST spelling and the usual GET body
    /// cap. Hydrate passes no stop token; poll passes its token to abandon the whole chunk on
    /// shutdown. The I/O worker calls `on_failure` on ordinary GET failures, so the callback
    /// must return promptly and must not call back into the synchronous object store.
    pub fn fetch_chunk_bounded<K: Send + 'static>(
        &self,
        chunk: Vec<(K, MirrorListedEntry)>,
        parallelism: usize,
        byte_budget: i64,
        token: Option<&CancellationToken>,
        on_failure: impl Fn(&K, ClientError) + Send + Sync + 'static,
    ) -> Result<Vec<ChunkFetchOutcome<K>>, ChunkFetchError>
    where
        C: 'static,
    {
        // The first key must be eligible to fetch on every nonempty pass so the caller's
        // worklist shrinks even if each successful GET uses the entire budget.
        if byte_budget < 1 {
            return Err(ChunkFetchError::InvalidByteBudget(byte_budget));
        }
        if parallelism == 0 {
            return Err(ChunkFetchError::InvalidParallelism(parallelism));
        }
        let get = |raw_relative: &str| {
            let key = format!("{}{raw_relative}", self.shared.key_prefix);
            let client = Arc::clone(&self.shared.client);
            async move { client.get(&key, None).await }
        };
        self.shared.io.run_fetch_chunk(
            chunk,
            parallelism,
            byte_budget as u64,
            token,
            get,
            on_failure,
        )
    }

    /// Checks for a regular file at the retained raw spelling before trusting an ETag.
    #[must_use = "a recorded ETag alone does not establish mirror presence"]
    fn mirror_has_raw(&self, raw_relative: &str) -> Result<bool, GlobPathError> {
        self.mirror_files().holds_raw(raw_relative)
    }

    /// The files Git's restore commit stages, as tree paths with the mirror-relative raw spelling
    /// to read: each key of the current listing, plus unlisted files a live dirty mark protects.
    /// Refuses without a listing or a complete mirror walk, when the mirror holds a link, when one
    /// of those files is missing, not regular, or behind a link, or when two of them name one file.
    pub fn reconcile_files(&self) -> Result<Vec<(TreePath, String)>, RootStoreError> {
        let current = self.shared.generation.load();
        let Some(current) = current.as_ref() else {
            return Err(RootStoreError::IncompleteScan);
        };
        let mut files: Vec<_> = current
            .listed
            .iter()
            .map(|(path, entry)| (path.clone(), entry.raw_relative.clone()))
            .collect();
        // The orphan sweep keeps these because their bucket write may not be listed yet. An
        // incomplete walk could miss one, and Git would then commit its deletion. The walk
        // skips links without counting itself incomplete, and mirror writes never make one.
        let scanned = self.scan()?;
        // `paths` refuses an incomplete scan, which may have no mirror directory to inspect.
        if scanned.complete
            && let Some(link) = self
                .mirror_files()
                .first_skipped_link(&scanned)
                .map_err(RootStoreError::Io)?
        {
            tracing::warn!(
                "restore reconcile refused: the mirror holds a symbolic link at '{link}'"
            );
            return Err(RootStoreError::IncompleteScan);
        }
        for path in self.mirror_files().paths(scanned, true)? {
            if !current.listed.contains_key(&path)
                && (self.shared.is_dirty)(&path)
                    .map_err(|error| RootStoreError::Other(Box::new(error)))?
            {
                let raw = self.shared.mirror.resolve_repo_relative_path(&path);
                files.push((path, raw));
            }
        }
        // Strict hydrate left every listed key held without a link, and the walk never follows
        // one, so this is a backstop for a link swapped in after the walk.
        let mirror_files = self.mirror_files();
        if let Some((_, raw)) = files
            .iter()
            .find(|(_, raw)| !mirror_files.holds_unlinked_raw(raw))
        {
            tracing::warn!(
                "restore reconcile refused: '{raw}' is not a regular file reached without a link"
            );
            return Err(RootStoreError::IncompleteScan);
        }
        // A case-insensitive mirror reaches one file through distinct keys such as `Guide.md`
        // and `guide.md`; staging both would give one key the other's bytes.
        let mut inodes = HashMap::new();
        for (_, raw) in &files {
            let metadata = self
                .shared
                .mirror_root
                .join(raw)
                .symlink_metadata()
                .map_err(RootStoreError::Io)?;
            if let Some(first) = inodes.insert((metadata.dev(), metadata.ino()), raw) {
                tracing::warn!(
                    "restore reconcile refused: '{first}' and '{raw}' name the same file"
                );
                return Err(RootStoreError::IncompleteScan);
            }
        }
        Ok(files)
    }

    /// Streams a history bundle to the target. Only a missing bundle returns false.
    #[must_use = "a missing bundle must not be treated as a successful download"]
    pub fn fetch_history_bundle_to(&self, target: &Path) -> Result<bool, ClientError> {
        self.history_bundles().fetch_to(target)
    }

    /// Writes an in-memory history bundle unconditionally to its reserved key.
    pub fn put_history_bundle(&self, bytes: &[u8]) -> Result<(), ClientError> {
        self.history_bundles().put(bytes)
    }

    /// Streams an unconditional history bundle upload, including for the final flush.
    pub fn put_history_bundle_from(&self, source: &Path) -> Result<(), ClientError> {
        self.history_bundles().put_from(source)
    }

    /// Streams a scheduled upload that the history shipper may cancel during shutdown.
    pub fn put_history_bundle_from_cancellable(
        &self,
        source: &Path,
        token: &CancellationToken,
    ) -> Result<(), ClientError> {
        self.history_bundles().put_from_cancellable(source, token)
    }

    fn history_bundles(&self) -> ObjectHistoryBundleStore<'_, C> {
        ObjectHistoryBundleStore::new(
            &*self.shared.client,
            &self.shared.io,
            &self.shared.key_prefix,
        )
    }
}

fn mirror_directory_failure(path: &Path, source: io::Error) -> ObjectHydrateError {
    let mut message = compat::decode_to_string(path.as_os_str().as_encoded_bytes());
    // Show just the path for permission denied (EACCES), already exists, and not found.
    // Other errors include the host's reason with the numeric OS error suffix removed.
    let errno = source.raw_os_error();
    if errno != Some(13)
        && !matches!(
            source.kind(),
            io::ErrorKind::AlreadyExists | io::ErrorKind::NotFound
        )
    {
        let mut reason = source.to_string();
        strip_os_error_suffix(&mut reason, &source);
        message.push_str(": ");
        message.push_str(&reason);
    }
    ObjectHydrateError::CreateMirror { message, source }
}

fn warn_poll_cycle_failure(failure: &(dyn Error + 'static)) {
    tracing::warn!(
        causes = %poll_failure_sources(failure),
        "object poll cycle failed ({failure}); retrying next cycle"
    );
}

fn poll_failure_sources(error: &(dyn Error + 'static)) -> String {
    // Keep the retry message stable and attach lower-level causes as structured log context. The message prints
    // `error` itself, so its text is left out here; a link repeating its parent's text is printed once, as
    // `compat::error_chain` does.
    let mut links: Vec<String> = std::iter::successors(Some(error), |&source| source.source())
        .map(ToString::to_string)
        .collect();
    links.dedup();
    links[1..].join(": ")
}

fn strip_os_error_suffix(message: &mut String, error: &io::Error) {
    if let Some(errno) = error.raw_os_error()
        && let Some(reason) = message.strip_suffix(&format!(" (os error {errno})"))
    {
        message.truncate(reason.len());
    }
}

type FetchCompletion<K> = Result<(usize, ChunkFetchOutcome<K>), Cancelled>;

enum FetchAbort {
    Cancelled,
    Task(tokio::task::JoinError),
}

impl ObjectIo {
    fn run_fetch_chunk<K, Get>(
        &self,
        chunk: Vec<(K, MirrorListedEntry)>,
        parallelism: usize,
        byte_budget: u64,
        token: Option<&CancellationToken>,
        get: impl Fn(&str) -> Get,
        on_failure: impl Fn(&K, ClientError) + Send + Sync + 'static,
    ) -> Result<Vec<ChunkFetchOutcome<K>>, ChunkFetchError>
    where
        K: Send + 'static,
        Get: Future<Output = Result<Option<FetchedObject>, ClientError>> + Send + 'static,
    {
        let mut tasks = tokio::task::JoinSet::new();
        // No caller can use more permits than there are entries. Also keep construction below
        // the semaphore's representable limit.
        let fetch_gate = Arc::new(Semaphore::new(
            parallelism.min(chunk.len()).min(Semaphore::MAX_PERMITS),
        ));

        let fetch = Self::fetch_chunk(
            &mut tasks,
            chunk,
            fetch_gate,
            byte_budget,
            token,
            get,
            on_failure,
        );
        let result = match token {
            Some(token) => self
                .run_cancellable(token, fetch)
                .unwrap_or(Err(FetchAbort::Cancelled)),
            None => self.run(fetch),
        };
        match result {
            Ok(outcomes) => Ok(outcomes),
            Err(abort) => {
                // Rust never interrupts threads. Dispose of the in-flight GET futures and
                // wait for their disposal before the caller can close the client.
                self.run(tasks.shutdown());
                if let FetchAbort::Task(error) = abort
                    && let Ok(payload) = error.try_into_panic()
                {
                    // A failed assertion or bug escapes without being reported as a failed GET.
                    resume_unwind(payload);
                }
                Err(Cancelled.into())
            }
        }
    }

    /// Runs only in the private object runtime. No local apply lock is needed while awaiting GETs.
    async fn fetch_chunk<K, Get>(
        tasks: &mut tokio::task::JoinSet<FetchCompletion<K>>,
        chunk: Vec<(K, MirrorListedEntry)>,
        gate: Arc<Semaphore>,
        byte_budget: u64,
        token: Option<&CancellationToken>,
        get: impl Fn(&str) -> Get,
        on_failure: impl Fn(&K, ClientError) + Send + Sync + 'static,
    ) -> Result<Vec<ChunkFetchOutcome<K>>, FetchAbort>
    where
        K: Send + 'static,
        Get: Future<Output = Result<Option<FetchedObject>, ClientError>> + Send + 'static,
    {
        let fetched_bytes = Arc::new(AtomicU64::new(0));
        let on_failure = Arc::new(on_failure);
        let mut completed = Vec::with_capacity(chunk.len());
        for (position, entry) in chunk.into_iter().enumerate() {
            // Admit keys in input order, including when only one permit is available. Collect
            // completed tasks while waiting so cancellation or a panic stops the whole chunk.
            let mut acquire = pin!(Arc::clone(&gate).acquire_owned());
            let permit = poll_fn(|cx| {
                while let Poll::Ready(Some(result)) = tasks.poll_join_next(cx) {
                    completed.push(fetch_completion(result)?);
                }
                acquire.as_mut().poll(cx).map_err(|_| FetchAbort::Cancelled)
            })
            .await?;
            // The chunk keeps every fetched body until apply, including assets. LIST can lie or
            // omit sizes, so count actual bodies before releasing their permits and check after
            // admission. No reservation is needed: only the already admitted GETs can overshoot,
            // each by at most its response cap. The client raises that cap for larger assets.
            if fetched_bytes.load(Ordering::SeqCst) >= byte_budget {
                completed.push((position, ChunkFetchOutcome::Deferred { entry }));
                continue;
            }
            let get = get(&entry.1.raw_relative);
            let fetched_bytes = Arc::clone(&fetched_bytes);
            let on_failure = Arc::clone(&on_failure);
            let gate = Arc::clone(&gate);
            let token = token.cloned();
            tasks.spawn(async move {
                let _permit = permit;
                if token.as_ref().is_some_and(CancellationToken::is_cancelled) {
                    gate.close();
                    return Err(Cancelled);
                }
                let outcome = match get.await {
                    Ok(Some(body)) => {
                        // Every counted byte still resides in a distinct live buffer, so the
                        // count fits in the address space.
                        fetched_bytes.fetch_add(body.bytes.len() as u64, Ordering::SeqCst);
                        ChunkFetchOutcome::Fetched { entry, body }
                    }
                    Ok(None) => ChunkFetchOutcome::Absent { key: entry.0 },
                    Err(ClientError::Cancelled) => {
                        // A cancelled chunk must neither warn for this key nor admit another GET.
                        gate.close();
                        return Err(Cancelled);
                    }
                    Err(failure) => {
                        on_failure(&entry.0, failure);
                        ChunkFetchOutcome::Failed { key: entry.0 }
                    }
                };
                Ok((position, outcome))
            });
        }
        while let Some(result) = tasks.join_next().await {
            completed.push(fetch_completion(result)?);
        }
        // GETs can finish out of order. Apply must walk the original chunk order.
        completed.sort_unstable_by_key(|(position, _)| *position);
        Ok(completed.into_iter().map(|(_, outcome)| outcome).collect())
    }
}

fn fetch_completion<K>(
    joined: Result<FetchCompletion<K>, tokio::task::JoinError>,
) -> Result<(usize, ChunkFetchOutcome<K>), FetchAbort> {
    joined
        .map_err(FetchAbort::Task)?
        .map_err(|_| FetchAbort::Cancelled)
}

impl<C: ObjectStoreClient + ?Sized + 'static> ContentStore for ObjectContentStore<C> {
    fn available(&self) -> Result<bool, RootStoreError> {
        Self::available(self)
    }

    fn scan(&self) -> Result<ScanResult, RootStoreError> {
        Self::scan(self)
    }

    fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        Self::read(self, path)
    }

    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        Self::read_classified(self, path)
    }

    fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        Self::list(self, dir)
    }

    fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        Self::stat(self, path)
    }

    fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        Self::write(self, path, bytes)
    }

    fn compare_and_swap_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError> {
        Ok(Self::compare_and_swap_write(
            self, path, base_hash, bytes, hasher,
        ))
    }

    fn create_exclusive(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        Ok(Self::create_exclusive(self, path, bytes, hasher))
    }

    fn write_asset_exclusive(
        &self,
        grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        Ok(Self::write_asset_exclusive(
            self, grant, path, bytes, hasher,
        ))
    }

    fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
        let handle = Self::watch(self, callbacks)?;
        Ok(Box::new(handle))
    }
}

impl<C: ObjectStoreClient + ?Sized> ObjectManifestProvider for ObjectContentStore<C> {
    fn latest_manifest(&self) -> Option<ObjectManifest> {
        Self::latest_manifest(self)
    }
}

#[cfg(test)]
impl ObjectContentStore<crate::S3ObjectClient> {
    #[must_use]
    pub(crate) fn transport_idle_for_test(&self) -> bool {
        !self.shared.client.transport_active_for_test()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::fs;
    use std::future::pending;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicBool, AtomicUsize};
    use std::time::Duration;

    use plainbase_domain::content::PercentCoding;
    use plainbase_fs::root_liveness_probe;

    use super::*;
    use crate::{Entry, S3ClientConfig, S3ObjectClient};

    fn fetch_entries(keys: impl IntoIterator<Item = char>) -> Vec<(char, MirrorListedEntry)> {
        keys.into_iter()
            .map(|key| {
                (
                    key,
                    MirrorListedEntry {
                        raw_relative: key.to_string(),
                        etag: format!("listed-{key}"),
                        declared_size: Some(0),
                    },
                )
            })
            .collect()
    }

    #[test]
    fn queued_fetch_rechecks_the_budget_after_acquiring_its_permit() {
        let io = ObjectIo::new().unwrap();
        let entries = fetch_entries('a'..='b');
        io.run(async {
            let mut tasks = tokio::task::JoinSet::new();
            let release = Arc::new(tokio::sync::Notify::new());
            let gets = Arc::new(Mutex::new(Vec::new()));
            let mut fetch = pin!(ObjectIo::fetch_chunk(
                &mut tasks,
                entries.clone(),
                Arc::new(Semaphore::new(1)),
                100,
                None,
                |key| {
                    let release = (key == "a").then(|| Arc::clone(&release));
                    let gets = Arc::clone(&gets);
                    let key = key.to_owned();
                    async move {
                        gets.lock().unwrap().push(key);
                        if let Some(release) = release {
                            release.notified().await;
                        }
                        Ok(Some(FetchedObject {
                            bytes: vec![0; 100],
                            etag: "fetched".into(),
                        }))
                    }
                },
                |_, _| panic!("GET should succeed"),
            ));
            // Poll until the second entry is waiting behind the held GET before releasing it.
            let waiting = poll_fn(|cx| Poll::Ready(fetch.as_mut().poll(cx))).await;
            assert!(waiting.is_pending());
            release.notify_one();
            let outcomes = tokio::time::timeout(Duration::from_secs(5), fetch)
                .await
                .unwrap()
                .unwrap_or_else(|_| panic!("fetch should complete"));
            assert!(matches!(
                outcomes.as_slice(),
                [ChunkFetchOutcome::Fetched { entry: first, .. }, ChunkFetchOutcome::Deferred { entry: second }]
                    if first == &entries[0] && second == &entries[1]
            ), "unexpected outcomes: {outcomes:?}");
            assert_eq!(*gets.lock().unwrap(), ["a"]);
        });
    }

    #[test]
    fn in_flight_bodies_finish_over_budget_and_outcomes_keep_apply_order() {
        let io = ObjectIo::new().unwrap();
        let entries = fetch_entries('a'..='c');
        io.run(async {
            let mut tasks = tokio::task::JoinSet::new();
            let first_started = Arc::new(tokio::sync::Notify::new());
            let second_finished = Arc::new(tokio::sync::Notify::new());
            let finished = Arc::new(Mutex::new(String::new()));
            let outcomes = tokio::time::timeout(
                Duration::from_secs(5),
                ObjectIo::fetch_chunk(
                    &mut tasks,
                    entries.clone(),
                    Arc::new(Semaphore::new(2)),
                    100,
                    None,
                    |key| {
                        let first_started = Arc::clone(&first_started);
                        let second_finished = Arc::clone(&second_finished);
                        let finished = Arc::clone(&finished);
                        let first = key == "a";
                        assert!(first || key == "b", "third GET exceeded the budget");
                        async move {
                            let (key, size) = if first {
                                first_started.notify_one();
                                second_finished.notified().await;
                                ('a', 20)
                            } else {
                                first_started.notified().await;
                                second_finished.notify_one();
                                ('b', 100)
                            };
                            finished.lock().unwrap().push(key);
                            Ok(Some(FetchedObject {
                                bytes: vec![size; size.into()],
                                etag: format!("fetched-{key}"),
                            }))
                        }
                    },
                    |_, _| panic!("GET should succeed"),
                ),
            )
            .await
            .unwrap()
            .unwrap_or_else(|_| panic!("fetch should complete"));
            assert_eq!(*finished.lock().unwrap(), "ba");
            assert!(matches!(
                outcomes.as_slice(),
                [
                    ChunkFetchOutcome::Fetched { entry: first, body: first_body },
                    ChunkFetchOutcome::Fetched { entry: second, body: second_body },
                    ChunkFetchOutcome::Deferred { entry: third },
                ] if first == &entries[0] && first_body.bytes == vec![20; 20] && first_body.etag == "fetched-a"
                    && second == &entries[1] && second_body.bytes == vec![100; 100] && second_body.etag == "fetched-b"
                    && third == &entries[2]
            ));
        });
    }

    #[test]
    fn cancelling_a_chunk_drops_its_pending_get_before_returning() {
        struct RecordDrop(Arc<AtomicBool>);

        impl Drop for RecordDrop {
            fn drop(&mut self) {
                // Requesting an abort returns while this GET still has cleanup to do.
                std::thread::sleep(Duration::from_millis(50));
                self.0.store(true, Ordering::Relaxed);
            }
        }

        let io = ObjectIo::new().unwrap();
        let token = CancellationToken::new();
        let dropped = Arc::new(AtomicBool::new(false));
        let result = io.run_fetch_chunk(
            fetch_entries('a'..='b'),
            1,
            100,
            Some(&token),
            |key| {
                assert_eq!(key, "a", "queued GET must not start");
                let token = token.clone();
                let dropped = Arc::clone(&dropped);
                async move {
                    let _record = RecordDrop(dropped);
                    token.cancel();
                    pending().await
                }
            },
            |_, _| panic!("cancellation must not warn for this key"),
        );
        assert!(matches!(result, Err(ChunkFetchError::Cancelled(Cancelled))));
        assert!(
            dropped.load(Ordering::Relaxed),
            "GET cleanup must finish before return"
        );
    }

    #[test]
    fn a_cancelled_get_aborts_the_chunk_without_warning_or_launching_the_tail() {
        let io = ObjectIo::new().unwrap();
        let gate = Arc::new(Semaphore::new(1));
        let gets = Mutex::new(Vec::new());
        let result = io.run(async {
            let mut tasks = tokio::task::JoinSet::new();
            ObjectIo::fetch_chunk(
                &mut tasks,
                fetch_entries('a'..='b'),
                Arc::clone(&gate),
                100,
                None,
                |key| {
                    gets.lock().unwrap().push(key.to_owned());
                    async { Err(ClientError::Cancelled) }
                },
                |_, _| panic!("cancellation must not warn for this key"),
            )
            .await
        });
        // Task completion can stop the driver before it tries to admit the next GET.
        assert!(gate.is_closed(), "a cancelled GET must close the gate");
        assert!(matches!(result, Err(FetchAbort::Cancelled)));
        assert_eq!(*gets.lock().unwrap(), ["a"]);
    }

    #[test]
    #[should_panic(expected = "GET probe assertion")]
    fn a_panicking_get_escapes_without_becoming_a_failed_key() {
        let io = ObjectIo::new().unwrap();
        let _ = io.run_fetch_chunk(
            fetch_entries('a'..='a'),
            1,
            100,
            None,
            |_| async { panic!("GET probe assertion") },
            |_, _| panic!("panic must not warn for this key"),
        );
    }

    fn mirror_store() -> (tempfile::TempDir, ObjectContentStore<S3ObjectClient>) {
        let io = Arc::new(ObjectIo::new().unwrap());
        let config = S3ClientConfig::new(
            "https://localhost".into(),
            "us-east-1".into(),
            "bucket".into(),
            "test".into(),
            "test".into(),
        );
        s3_mirror_store(io, config)
    }

    #[cfg(debug_assertions)]
    #[test]
    fn the_object_io_bridge_rejects_work_under_the_actual_apply_guard() {
        let (_temp, store) = mirror_store();
        let rejected = catch_unwind(AssertUnwindSafe(|| {
            let _apply = store.lock_apply();
            store.shared.io.run(std::future::ready(()));
        }));
        assert!(
            rejected.is_err(),
            "a held apply lock must trip the I/O bridge"
        );
        // The guard unwound and restored the caller thread's marker.
        store.shared.io.run(std::future::ready(()));
    }

    pub(crate) fn s3_mirror_store(
        io: Arc<ObjectIo>,
        config: S3ClientConfig,
    ) -> (tempfile::TempDir, ObjectContentStore<S3ObjectClient>) {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("mirror");
        fs::create_dir(&root).unwrap();
        let mirror = Arc::new(LocalContentStore::new(root.clone()).unwrap());
        let state = Arc::new(MirrorState::new(temp.path().join("mirror-state.json")));
        let client = S3ObjectClient::new(config, Arc::clone(&io)).unwrap();
        let mut options = ObjectContentStoreOptions::new(
            root,
            RootBinding::new("https://localhost|bucket|"),
            String::new(),
            Duration::from_secs(60),
            Arc::new(|_| Ok(false)),
        );
        options.rows_at_start = Arc::new(|| {
            Ok(RowsAtStart {
                rows: IndexSet::new(),
                binding_epoch: BindingEpoch::new(17),
            })
        });
        let store = ObjectContentStore::new(Arc::new(client), io, mirror, state, options).unwrap();
        (temp, store)
    }

    pub(crate) fn seed_cas_cache(
        store: &ObjectContentStore<S3ObjectClient>,
        path: &TreePath,
        bytes: &[u8],
        etag: &str,
    ) {
        store
            .mirror_files()
            .write_raw(&store.shared.mirror.resolve_repo_relative_path(path), bytes)
            .unwrap();
        store.mirror().scan().unwrap();
        store
            .shared
            .state
            .record_confirmed(path.clone(), etag.into());
    }

    #[test]
    fn cas_attempts_one_connection_when_connect_is_refused_or_never_completes() {
        for stalls in [false, true] {
            let calls = Arc::new(AtomicUsize::new(0));
            let attempts = Arc::clone(&calls);
            let io = ObjectIo::with_test_connector(Box::new(move |host, port| {
                assert_eq!((host, port), ("localhost", 80));
                attempts.fetch_add(1, Ordering::SeqCst);
                Box::pin(async move {
                    if stalls {
                        pending().await
                    } else {
                        Err(io::Error::new(
                            io::ErrorKind::ConnectionRefused,
                            "scripted connect refusal",
                        ))
                    }
                })
            }))
            .unwrap();
            let mut config = S3ClientConfig::new(
                "http://localhost".into(),
                "us-east-1".into(),
                "bucket".into(),
                "test".into(),
                "test".into(),
            );
            config.connect_timeout_millis = 50;
            config.request_timeout_millis = 5_000;
            let (_temp, store) = s3_mirror_store(Arc::new(io), config);
            let path = TreePath::require("page.md").unwrap();
            seed_cas_cache(&store, &path, b"original", "\"old\"");
            let hasher = |bytes: &[u8]| String::from_utf8(bytes.to_vec()).unwrap();

            let result = store.compare_and_swap_write(&path, "original", b"replacement", &hasher);

            let cause = if stalls {
                "object connect timed out"
            } else {
                "scripted connect refusal"
            };
            assert_eq!(result, CasResult::unreadable(cause));
            assert_eq!(
                calls.load(Ordering::SeqCst),
                1,
                "CAS must skip readback on pre-send failure"
            );
            assert_eq!(
                store.read(&path).unwrap().as_deref(),
                Some(b"original".as_slice())
            );
            assert_eq!(
                store.shared.state.etag_of(&path).as_deref(),
                Some("\"old\"")
            );
        }
    }

    fn publish_list(store: &ObjectContentStore<S3ObjectClient>, entries: &[(&str, &str)]) {
        let generation = store
            .list_bucket(|prefix, token| {
                assert_eq!(prefix, "");
                assert_eq!(token, None);
                Ok(Listing {
                    contents: entries
                        .iter()
                        .map(|&(path, etag)| Entry {
                            key: PercentCoding::encode_segment(path),
                            etag: etag.into(),
                            size: None,
                        })
                        .collect(),
                    is_truncated: false,
                    next_continuation_token: None,
                })
            })
            .unwrap();
        store.shared.generation.store(Some(Arc::new(generation)));
    }

    #[test]
    fn a_complete_listing_requires_a_regular_file_at_the_recorded_etag() {
        let (_temp, store) = mirror_store();
        let path = TreePath::require("café.md").unwrap();
        let raw = "cafe\u{301}.md";
        let file = store.shared.mirror_root.join(raw);
        store.mirror_files().write_raw(raw, b"body").unwrap();
        store
            .shared
            .state
            .record_confirmed(path.clone(), "old".into());
        publish_list(&store, &[(raw, "current")]);

        let manifest = ObjectManifestProvider::latest_manifest(&store).unwrap();
        assert_eq!(manifest.binding, store.shared.binding);
        assert_eq!(manifest.listed, [path.clone()].into_iter().collect());
        assert!(manifest.rows_at_start.is_empty());
        assert_eq!(manifest.binding_epoch, BindingEpoch::new(17));
        let stale = store.scan().unwrap();
        assert!(!stale.complete);
        assert_eq!(stale.files[0].path, path);
        assert_eq!(
            store.read(&path).unwrap().as_deref(),
            Some(b"body".as_slice())
        );

        store.shared.state.record_confirmed(path, "current".into());
        assert!(store.scan().unwrap().complete);
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        assert!(!store.scan().unwrap().complete);
    }

    #[test]
    fn a_split_bucket_warns_when_the_split_appears_or_changes_not_on_every_listing() {
        let (_temp, store) = mirror_store();
        let split = ["caf\u{e9}/a.md", "cafe\u{301}/b.md"];
        let listings: [&[&str]; 5] = [
            &split,
            &split,
            &["caf\u{e9}/a.md"],
            &split,
            &["x/caf\u{e9}/a.md", "x/cafe\u{301}/b.md"],
        ];
        let warnings = crate::mirror_state::tests::Warnings::default();
        let mut counts = Vec::new();
        for keys in listings {
            warnings.capture(|| {
                store
                    .list_generation(|_, _| {
                        Ok(Listing {
                            contents: keys
                                .iter()
                                .map(|key| Entry {
                                    key: PercentCoding::encode_segment(key),
                                    etag: "e".into(),
                                    size: None,
                                })
                                .collect(),
                            is_truncated: false,
                            next_continuation_token: None,
                        })
                    })
                    .unwrap();
            });
            counts.push(
                warnings
                    .0
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|warning| warning.contains("the next start will refuse"))
                    .count(),
            );
        }
        assert_eq!(counts, [1, 1, 1, 2, 3]);
    }

    #[test]
    fn git_stages_the_spelling_a_write_applied_after_the_listing_drops_its_folder() {
        let (_temp, store) = mirror_store();
        store
            .mirror_files()
            .write_raw("cafe\u{301}/new.md", b"new")
            .unwrap();
        publish_list(&store, &[("other.md", "e")]);

        assert_eq!(
            store.repo_relative_path(&TreePath::require("caf\u{e9}/new.md").unwrap()),
            "cafe\u{301}/new.md"
        );
    }

    #[test]
    fn git_staging_keeps_the_key_spelling_for_a_dot_path() {
        let (_temp, store) = mirror_store();
        let folder = store.shared.mirror_root.join(".plainbase/cafe\u{301}");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("x.md"), b"x").unwrap();

        assert_eq!(
            store.repo_relative_path(&TreePath::require(".plainbase/caf\u{e9}/x.md").unwrap()),
            ".plainbase/caf\u{e9}/x.md"
        );
    }

    struct RestorePermissions<'a>(&'a Path, fs::Permissions);

    impl Drop for RestorePermissions<'_> {
        fn drop(&mut self) {
            let _ = fs::set_permissions(self.0, self.1.clone());
        }
    }

    #[test]
    fn an_incomplete_mirror_walk_stays_incomplete() {
        let (_temp, store) = mirror_store();
        let path = TreePath::require("listed.md").unwrap();
        seed_cas_cache(&store, &path, b"body", "current");
        publish_list(&store, &[("listed.md", "current")]);

        let stray = store.shared.mirror_root.join("stray");
        let note = stray.join("note.md");
        fs::create_dir(&stray).unwrap();
        fs::write(&note, b"stray").unwrap();
        assert!(store.scan().unwrap().complete);

        let _restore = RestorePermissions(&stray, fs::metadata(&stray).unwrap().permissions());
        fs::set_permissions(&stray, fs::Permissions::from_mode(0o444)).unwrap();
        match note.symlink_metadata() {
            Ok(_) => {
                eprintln!(
                    "skipping permission assertion: this user bypasses directory search permissions"
                );
                return;
            }
            Err(error) => assert_eq!(error.kind(), io::ErrorKind::PermissionDenied),
        }
        let scanned = store.scan().unwrap();
        assert!(!scanned.complete);
        let error = store
            .mirror_files()
            .paths(scanned, true)
            .expect_err("incomplete mirror walk supplied strict paths");
        assert!(matches!(error, RootStoreError::IncompleteScan), "{error:?}");
    }

    /// Records each raw file as confirmed, publishes them, and checks that the raw-path proof
    /// alone would call the scan complete.
    fn publish_raw_files(store: &ObjectContentStore<S3ObjectClient>, raws: &[&str]) {
        for raw in raws {
            let path = TreePath::of(raw).unwrap();
            store.shared.state.record_confirmed(path, "current".into());
        }
        let entries: Vec<_> = raws.iter().map(|&raw| (raw, "current")).collect();
        publish_list(store, &entries);
        let listed = ObjectManifestProvider::latest_manifest(store)
            .unwrap()
            .listed;
        assert_eq!(listed.len(), raws.len());
        assert!(store.scan().unwrap().complete);
    }

    /// Lists `linked/note.md` at its recorded ETag, with `linked` a link to an outside directory
    /// holding that file.
    fn publish_a_listed_file_behind_a_symlinked_parent(
        temp: &tempfile::TempDir,
        store: &ObjectContentStore<S3ObjectClient>,
    ) {
        use std::os::unix::fs::symlink;

        let outside = temp.path().join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("note.md"), b"body").unwrap();
        symlink(&outside, store.shared.mirror_root.join("linked")).unwrap();
        let path = TreePath::require("linked/note.md").unwrap();
        store.shared.state.record_confirmed(path, "current".into());
        publish_list(store, &[("linked/note.md", "current")]);
    }

    #[test]
    fn a_listed_file_behind_a_symlinked_parent_is_not_held() {
        let (temp, store) = mirror_store();
        publish_a_listed_file_behind_a_symlinked_parent(&temp, &store);

        // The walk skips the link, so a complete scan would supply absence evidence for a listed page.
        let scanned = store.scan().unwrap();
        assert!(scanned.files.is_empty());
        assert!(!scanned.complete);
        assert!(!store.mirror_has_raw("linked/note.md").unwrap());
    }

    #[test]
    fn reconcile_files_refuse_a_listed_file_behind_a_symlinked_parent() {
        let (temp, store) = mirror_store();
        publish_a_listed_file_behind_a_symlinked_parent(&temp, &store);

        let result = store.reconcile_files();
        assert!(
            matches!(result, Err(RootStoreError::IncompleteScan)),
            "{result:?}"
        );
    }

    #[test]
    fn reconcile_files_refuse_listed_keys_that_name_one_file() {
        let (_temp, store) = mirror_store();
        store.mirror_files().write_raw("guide.md", b"body").unwrap();
        if !store.shared.mirror_root.join("Guide.md").exists() {
            eprintln!("skipping case alias assertion: this filesystem is case-sensitive");
            return;
        }
        publish_raw_files(&store, &["Guide.md", "guide.md"]);

        let warnings = crate::mirror_state::tests::Warnings::default();
        let mut result = None;
        warnings.capture(|| result = Some(store.reconcile_files()));
        let result = result.unwrap();
        assert!(
            matches!(result, Err(RootStoreError::IncompleteScan)),
            "{result:?}"
        );
        assert_eq!(
            *warnings.0.lock().unwrap(),
            ["restore reconcile refused: 'Guide.md' and 'guide.md' name the same file"]
        );
    }

    #[test]
    fn reconcile_files_refuse_listed_keys_hard_linked_to_one_file() {
        let (_temp, store) = mirror_store();
        store.mirror_files().write_raw("a.md", b"body").unwrap();
        let root = &store.shared.mirror_root;
        fs::hard_link(root.join("a.md"), root.join("b.md")).unwrap();
        publish_raw_files(&store, &["a.md", "b.md"]);

        let warnings = crate::mirror_state::tests::Warnings::default();
        let mut result = None;
        warnings.capture(|| result = Some(store.reconcile_files()));
        let result = result.unwrap();
        assert!(
            matches!(result, Err(RootStoreError::IncompleteScan)),
            "{result:?}"
        );
        assert_eq!(
            *warnings.0.lock().unwrap(),
            ["restore reconcile refused: 'a.md' and 'b.md' name the same file"]
        );
    }

    #[test]
    fn reconcile_files_take_listed_files_split_across_nfc_twin_directories() {
        let (_temp, store) = mirror_store();
        let nfc = store.shared.mirror_root.join("caf\u{e9}");
        let nfd = store.shared.mirror_root.join("cafe\u{301}");
        fs::create_dir(&nfc).unwrap();
        if let Err(error) = fs::create_dir(&nfd) {
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
            eprintln!(
                "skipping NFC twin assertion: this filesystem folds NFC and NFD directory names"
            );
            return;
        }
        assert_eq!(fs::read_dir(&store.shared.mirror_root).unwrap().count(), 2);
        fs::write(nfc.join("a.md"), b"a").unwrap();
        fs::write(nfd.join("b.md"), b"b").unwrap();
        publish_raw_files(&store, &["caf\u{e9}/a.md", "cafe\u{301}/b.md"]);

        assert_eq!(
            store.reconcile_files().unwrap(),
            [
                (
                    TreePath::require("café/a.md").unwrap(),
                    "caf\u{e9}/a.md".to_owned()
                ),
                (
                    TreePath::require("café/b.md").unwrap(),
                    "cafe\u{301}/b.md".to_owned()
                ),
            ]
        );
    }

    #[test]
    fn mirror_walk_includes_an_undecodable_sidecar_and_excludes_a_symlink() {
        use std::os::unix::fs::symlink;

        let (_temp, store) = mirror_store();
        let folder = store.shared.mirror_root.join("cafe\u{301}");
        let linked = store.shared.mirror_root.join("linked");
        fs::create_dir(&folder).unwrap();
        fs::create_dir(&linked).unwrap();
        let sidecar = folder.join("_folder.yaml");
        fs::write(&sidecar, [0xff]).unwrap();
        symlink(&sidecar, linked.join("_folder.yaml")).unwrap();
        publish_list(&store, &[]);

        let scanned = store.scan().unwrap();
        assert!(scanned.complete);
        assert_eq!(scanned.folders.len(), 2);
        assert!(scanned.folders.iter().all(|folder| folder.meta.is_none()));
        let paths = store.mirror_files().paths(scanned, true).unwrap();
        assert_eq!(
            paths.into_iter().collect::<Vec<_>>(),
            [TreePath::require("café/_folder.yaml").unwrap()]
        );
    }

    #[test]
    fn first_skipped_link_finds_links_inside_an_entered_folder() {
        use std::os::unix::fs::symlink;

        // One link per mirror: directory order is unspecified.
        for (name, target_is_dir) in [("linked", true), ("note.md", false)] {
            let (temp, store) = mirror_store();
            let outside = temp.path().join("outside");
            fs::create_dir(&outside).unwrap();
            fs::write(outside.join("note.md"), b"body").unwrap();
            let target = if target_is_dir {
                outside
            } else {
                outside.join("note.md")
            };
            fs::create_dir(store.shared.mirror_root.join("real")).unwrap();
            symlink(&target, store.shared.mirror_root.join("real").join(name)).unwrap();
            publish_list(&store, &[]);

            let scanned = store.scan().unwrap();
            assert!(scanned.complete);
            assert_eq!(
                store.mirror_files().first_skipped_link(&scanned).unwrap(),
                Some(format!("real/{name}"))
            );
        }
    }

    #[test]
    fn a_bound_blank_mirror_uses_the_live_listing_and_a_lost_root_keeps_its_io_error() {
        let (_temp, store) = mirror_store();
        let path = TreePath::require("deploy.md").unwrap();
        store
            .mirror_files()
            .write_raw(
                &store.shared.mirror.resolve_repo_relative_path(&path),
                b"body",
            )
            .unwrap();
        store
            .shared
            .mirror_probe
            .store(Some(Arc::new(Box::new(root_liveness_probe(
                &store.shared.mirror_root,
                || {},
            )))));
        publish_list(&store, &[("deploy.md", "current")]);
        store.scan().unwrap();
        assert!(store.available().unwrap());

        // Empty the existing directory so inode allocation cannot hide the test's cause.
        fs::remove_file(store.shared.mirror_root.join("deploy.md")).unwrap();
        assert!(!store.available().unwrap());
        assert_eq!(store.read_classified(&path).unwrap(), StoreRead::RootDown);
        publish_list(&store, &[]);
        assert!(store.available().unwrap());
        assert!(store.scan().unwrap().complete);

        fs::remove_dir(&store.shared.mirror_root).unwrap();
        assert!(!store.available().unwrap());
        assert!(
            matches!(store.scan(), Err(RootStoreError::Io(error)) if error.kind() == io::ErrorKind::NotFound)
        );
        assert_eq!(store.read_classified(&path).unwrap(), StoreRead::RootDown);
    }

    // The warning already prints the failure. Omit causes that repeat their parent.
    #[test]
    fn poll_causes_leave_out_a_link_that_repeats_its_parent() {
        let repeated = ObjectStoreException::with_source(
            "list failed",
            ObjectStoreException::with_source("list failed", io::Error::other("connection reset")),
        );
        assert_eq!(poll_failure_sources(&repeated), "connection reset");
        let distinct = ObjectStoreException::with_source(
            "list failed",
            ObjectStoreException::with_source(
                "transport failed",
                io::Error::other("connection reset"),
            ),
        );
        assert_eq!(
            poll_failure_sources(&distinct),
            "transport failed: connection reset"
        );
        let repeated_below = ObjectStoreException::with_source(
            "list failed",
            ObjectStoreException::with_source(
                "transport failed",
                ObjectStoreException::with_source(
                    "transport failed",
                    io::Error::other("connection reset"),
                ),
            ),
        );
        assert_eq!(
            poll_failure_sources(&repeated_below),
            "transport failed: connection reset"
        );
        assert_eq!(poll_failure_sources(&io::Error::other("EIO")), "");
    }
}
