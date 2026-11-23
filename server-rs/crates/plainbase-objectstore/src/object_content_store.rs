//! Port of `server/src/main/kotlin/com/plainbase/frameworks/objectstore/ObjectContentStore.kt`.

use std::error::Error;
use std::future::{Future, poll_fn};
use std::io;
use std::panic::resume_unwind;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::{fmt, fs};

use arc_swap::ArcSwapOption;
use indexmap::IndexSet;
use plainbase_domain::content::{ContentEntry, ContentStat, ScanResult, StoreRead, TreePath};
use plainbase_domain::kt;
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
    ObjectListError, ObjectMirrorFiles, ObjectStoreClient, ObjectStoreException,
};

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
        // Adding first could wrap after a giant object. A lone oversized entry must close on
        // any follower. LIST emits nonnegative sizes; signed values from in-process callers
        // still use the JVM's long arithmetic.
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
}

/// Reads the durable rows and their epoch together, before a generation's first LIST page.
pub type RowsAtStartProvider = dyn Fn() -> Result<RowsAtStart, StoreError> + Send + Sync;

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
}

impl ObjectContentStoreOptions {
    /// Supplies ordinary mirror defaults. An offline store without an index has no rows to
    /// cover and its observations cannot establish that any indexed binding is gone.
    pub fn new(mirror_root: PathBuf, binding: RootBinding, key_prefix: String) -> Self {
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
pub struct ObjectContentStore<C: ObjectStoreClient + ?Sized> {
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
    /// Creates a store without listing the bucket, materializing the mirror or attesting to it.
    pub fn new(
        client: Arc<C>,
        io: Arc<ObjectIo>,
        mirror: Arc<LocalContentStore>,
        state: Arc<MirrorState>,
        options: ObjectContentStoreOptions,
    ) -> io::Result<Self> {
        Ok(Self {
            client,
            io,
            mirror,
            state,
            binding: options.binding,
            rows_at_start: options.rows_at_start,
            key_prefix: options.key_prefix,
            mirror_root: absolute_normalized(&options.mirror_root)?,
            ignore_rules: options.ignore_rules,
            atomics: options.atomics,
            fetch_byte_budget: options.fetch_byte_budget,
            fetch_parallelism: options.fetch_parallelism,
            generation: ArcSwapOption::empty(),
            mirror_probe: ArcSwapOption::empty(),
            apply_lock: Mutex::new(()),
        })
    }

    /// The served mirror adapter, also used to resolve retained repository paths for Git.
    pub fn mirror(&self) -> &Arc<LocalContentStore> {
        &self.mirror
    }

    /// Identifies the bucket named by the durable binding latch.
    pub fn binding(&self) -> &RootBinding {
        &self.binding
    }

    /// Checks the served tree. Before hydration a missing mirror is honest empty preview state.
    /// Afterwards a lost mirror must not make indexed pages disappear. A directory inode can be
    /// reused, so reject a blank mirror too when the latest LIST held pages. The live LIST lets a
    /// drained bucket become legitimately empty and covers pages first populated by a poll.
    #[must_use = "mirror availability determines whether a missing read can report no bytes"]
    pub fn available(&self) -> Result<bool, RootStoreError> {
        let probe = self.mirror_probe.load();
        let Some(probe) = probe.as_ref() else {
            return Ok(true);
        };
        // The mirror is app-owned derived state that nobody intentionally empties. A blank mirror
        // is lost if the live LIST still has pages. Operators can empty a local root, so it stays available.
        let bucket_holds_pages = self
            .generation
            .load()
            .as_ref()
            .is_some_and(|generation| !generation.listed.is_empty());
        Ok(probe(&self.mirror_root) && !(bucket_holds_pages && is_blank(&self.mirror_root)))
    }

    /// Scans only the mirror. Before hydration, a missing tree is empty with no walk authority.
    /// After hydration, a missing tree yields the local I/O failure so root-loss classification
    /// can skip it and carry the old snapshot forward.
    pub fn scan(&self) -> Result<ScanResult, RootStoreError> {
        if self.mirror_probe.load().is_none() && !self.mirror_root.is_dir() {
            return Ok(ScanResult {
                files: Vec::new(),
                folders: Vec::new(),
                issues: Vec::new(),
                complete: false,
            });
        }
        let mut scanned = self.mirror.scan()?;
        // A complete walk is only one prerequisite for an absence proof. The index also
        // requires selected page bytes and passing binding and proof checks. An incomplete scan
        // still serves the files it did find and supplies no new retirement evidence.
        scanned.complete = self.mirror_holds_generation()?;
        Ok(scanned)
    }

    fn mirror_holds_generation(&self) -> Result<bool, RootStoreError> {
        let current = self.generation.load();
        let Some(current) = current.as_ref() else {
            return Ok(false);
        };
        for (path, entry) in &current.listed {
            // A directory, a stale ETag, or a missing file after a failed GET cannot witness bytes.
            if !self
                .mirror_has_raw(&entry.raw_relative)
                .map_err(|error| RootStoreError::Other(Box::new(error)))?
                || self.state.etag_of(path).as_ref() != Some(&entry.etag)
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// The most recent complete bucket observation, if this store has made one.
    #[must_use]
    pub fn latest_manifest(&self) -> Option<ObjectManifest> {
        self.generation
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
        let known = self.state.snapshot();
        if known.is_empty() {
            return;
        }
        {
            let _apply = self
                .apply_lock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for path in known.keys() {
                self.state.invalidate(path);
            }
            self.state.persist();
        }
        tracing::warn!(
            "root binding {} is not TRUSTED: forgetting the recorded generation of all {} mirror file(s) so the next hydrate re-fetches every one of them FROM THIS BUCKET. A binding is witnessed with bytes we fetched from it, never with bytes we happen to still be holding",
            self.binding.value(),
            known.len()
        );
    }

    /// Serves retained local bytes, even when the bucket cannot be reached.
    pub fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.mirror.read(path)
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
        self.mirror.list(dir)
    }

    /// Stats an entry through the local mirror.
    #[must_use]
    pub fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        self.mirror.stat(path)
    }

    /// Closes the owned client at command exit or server shutdown. The mirror is plain files.
    pub fn close(&self) {
        self.client.close();
    }

    /// Materializes the bucket mirror while the caller holds the data directory lock at boot.
    /// The first LIST doubles as the credential and transport self-check. A failed check refuses
    /// boot, with no degraded boot or trust-all retry. Restore uses strict hydration so history
    /// reconciliation cannot mistake missing mirror bytes for deletions.
    /// Read the live dirty journal once, just before deleting bucket-absent files.
    pub fn hydrate(
        &self,
        strict: bool,
        dirty_paths: impl FnOnce() -> Result<IndexSet<TreePath>, StoreError>,
    ) -> Result<(), ObjectHydrateError>
    where
        C: 'static,
    {
        // Keep directory creation out of construction so preview never creates a mirror.
        fs::create_dir_all(&self.mirror_root)
            .map_err(|source| mirror_directory_failure(&self.mirror_root, source))?;
        // Each hydrate binds liveness to the tree it is about to fill.
        self.mirror_probe
            .store(Some(Arc::new(Box::new(root_liveness_probe(
                &self.mirror_root,
                || {},
            )))));
        let before = self.state.snapshot();
        let generation = self
            .list_generation(|prefix, token| self.io.run(self.client.list(prefix, token, None)))
            .map_err(|failure| ObjectHydrateError::List(self.boot_refusal(failure)))?;
        let listed = &generation.listed;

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
                    self.fetch_parallelism,
                    self.fetch_byte_budget,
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
                self.state.persist();
            }
            // Only budget deferrals return. Each pass attempts at least its first key and
            // every failure or 404 is terminal for this hydrate, so the worklist shrinks.
            pending = deferred;
        }

        let dirty = dirty_paths()?;
        // Keep the first occurrence from the state snapshot, then visit orphaned mirror files
        // and sidecars even if their state entries were lost.
        let mut candidates: IndexSet<_> = before.into_keys().collect();
        candidates.extend(self.authoritative_mirror_paths()?);
        for path in candidates {
            // The write-ahead mark precedes the bucket write, so a live dirty mark protects a
            // file whose durable write may not be visible to this LIST yet.
            if listed.contains_key(&path) || dirty.contains(&path) {
                continue;
            }
            if self.delete_mirror_file(&path) {
                self.state.invalidate(&path);
            } else if strict {
                // A surviving stale file would masquerade as authoritative during reconciliation.
                return Err(ObjectHydrateError::Strict(ObjectStoreException::new(
                    format!(
                        "strict hydrate (restore path): deleting bucket-absent mirror file '{path}' failed; \
                     the mirror would be incomplete for the boot reconcile"
                    ),
                )));
            }
        }
        self.state.persist();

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
                    self.state.invalidate(&key);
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
        // A mark for a write that never landed will drift-skip when reconciled. Boot scans the
        // whole parent to catch stale NFC siblings the narrower poll sweep cannot name.
        let result = Self::retry_mirror_write(|| {
            self.write_mirror_raw(&entry.raw_relative, &body.bytes, true)
        });
        match result {
            Ok(()) => {
                self.state.record_confirmed(path, body.etag);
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
                self.state.invalidate(&path);
                Ok(false)
            }
        }
    }

    fn retry_mirror_write(
        mut write: impl FnMut() -> Result<(), MirrorWriteError>,
    ) -> Result<(), MirrorWriteError> {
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
        self.generation.store(Some(Arc::clone(&generation)));
        Ok(generation)
    }

    fn write_mirror_raw(
        &self,
        raw_relative: &str,
        bytes: &[u8],
        full_nfc_sweep: bool,
    ) -> Result<(), MirrorWriteError> {
        self.mirror_files()
            .write_raw(raw_relative, bytes, full_nfc_sweep)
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
            &self.mirror_root,
            &self.mirror,
            &self.ignore_rules,
            &*self.atomics,
        )
    }

    /// Captures a complete bucket generation for the caller to publish. The caller supplies the
    /// page bridge so a poll can cancel an in-flight request independently of boot hydration.
    pub fn list_bucket(
        &self,
        list_page: impl FnMut(&str, Option<&str>) -> Result<Listing, ClientError>,
    ) -> Result<ObjectGeneration, ObjectListError> {
        let files = self.mirror_files();
        ObjectBucketLister::new(&self.key_prefix, &self.binding, &files)
            .list_generation(&*self.rows_at_start, list_page)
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
            let key = format!("{}{raw_relative}", self.key_prefix);
            let client = Arc::clone(&self.client);
            async move { client.get(&key, None).await }
        };
        self.io.run_fetch_chunk(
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

    /// Enumerates the mirror, including folder sidecars. Git reconciles against these paths only after strict hydration, so
    /// its remove set follows the bucket view, never raw disk absence.
    pub fn authoritative_mirror_paths(&self) -> Result<IndexSet<TreePath>, RootStoreError> {
        self.mirror_files().paths(|| self.scan())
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
        ObjectHistoryBundleStore::new(&*self.client, &self.io, &self.key_prefix)
    }
}

fn mirror_directory_failure(path: &Path, source: io::Error) -> ObjectHydrateError {
    let mut message = kt::decode_to_string(path.as_os_str().as_encoded_bytes());
    // The JVM's common NIO refusals show the path alone. Other errors include the host's
    // reason without Rust's numeric OS error suffix.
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

impl<C: ObjectStoreClient + ?Sized> ObjectManifestProvider for ObjectContentStore<C> {
    fn latest_manifest(&self) -> Option<ObjectManifest> {
        Self::latest_manifest(self)
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::future::pending;
    use std::sync::atomic::AtomicBool;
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
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("mirror");
        fs::create_dir(&root).unwrap();
        let mirror = Arc::new(LocalContentStore::new(root.clone()).unwrap());
        let state = Arc::new(MirrorState::new(temp.path().join("mirror-state.json")));
        let io = Arc::new(ObjectIo::new().unwrap());
        let client = S3ObjectClient::new(
            S3ClientConfig::new(
                "https://localhost".into(),
                "us-east-1".into(),
                "bucket".into(),
                "test".into(),
                "test".into(),
            ),
            Arc::clone(&io),
        )
        .unwrap();
        let mut options = ObjectContentStoreOptions::new(
            root,
            RootBinding::new("https://localhost|bucket|"),
            String::new(),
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

    fn publish_list(store: &ObjectContentStore<S3ObjectClient>, entry: Option<(&str, &str)>) {
        let generation = store
            .list_bucket(|prefix, token| {
                assert_eq!(prefix, "");
                assert_eq!(token, None);
                Ok(Listing {
                    contents: entry
                        .into_iter()
                        .map(|(path, etag)| Entry {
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
        store.generation.store(Some(Arc::new(generation)));
    }

    #[test]
    fn a_complete_listing_requires_a_regular_file_at_the_recorded_etag() {
        let (_temp, store) = mirror_store();
        let path = TreePath::require("café.md").unwrap();
        let raw = "cafe\u{301}.md";
        let file = store.mirror_root.join(raw);
        store.mirror_files().write_raw(raw, b"body", false).unwrap();
        store.state.record_confirmed(path.clone(), "old".into());
        publish_list(&store, Some((raw, "current")));

        let manifest = ObjectManifestProvider::latest_manifest(&store).unwrap();
        assert_eq!(manifest.binding, store.binding);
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

        store.state.record_confirmed(path, "current".into());
        assert!(store.scan().unwrap().complete);
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        assert!(!store.scan().unwrap().complete);
    }

    #[test]
    fn a_bound_blank_mirror_uses_the_live_listing_and_a_lost_root_keeps_its_io_error() {
        let (_temp, store) = mirror_store();
        let path = TreePath::require("deploy.md").unwrap();
        store.mirror.write_mirror(&path, b"body").unwrap();
        store
            .mirror_probe
            .store(Some(Arc::new(Box::new(root_liveness_probe(
                &store.mirror_root,
                || {},
            )))));
        publish_list(&store, Some(("deploy.md", "current")));
        store.scan().unwrap();
        assert!(store.available().unwrap());

        // Empty the existing directory so inode allocation cannot hide the test's cause.
        fs::remove_file(store.mirror_root.join("deploy.md")).unwrap();
        assert!(!store.available().unwrap());
        assert_eq!(store.read_classified(&path).unwrap(), StoreRead::RootDown);
        publish_list(&store, None);
        assert!(store.available().unwrap());
        assert!(store.scan().unwrap().complete);

        fs::remove_dir(&store.mirror_root).unwrap();
        assert!(!store.available().unwrap());
        assert!(
            matches!(store.scan(), Err(RootStoreError::Io(error)) if error.kind() == io::ErrorKind::NotFound)
        );
        assert_eq!(store.read_classified(&path).unwrap(), StoreRead::RootDown);
    }
}
