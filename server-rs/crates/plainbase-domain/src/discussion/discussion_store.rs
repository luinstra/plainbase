//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/DiscussionStore.kt`.

use std::ops::ControlFlow;
use std::time::Duration;

use indexmap::{IndexMap, IndexSet};
use time::OffsetDateTime;

use super::{Comment, DiscussionId, EntryName, Stamp};
use crate::root::RootName;
use crate::service::RootStoreError;

/// Filesystem-facing port for the raw files that remain authoritative for a discussion.
///
/// `visit` hands each discussion directory to `visitor`, with `true` when the entry is a symbolic link. Kotlin's
/// visitors stop the walk by throwing out of it, except that LocalDiscussionStore.kt:209-239 catches IOException
/// (including one from a visitor) as CollectionVisit.Failed. Store adapters must preserve the walk-IO catch. This
/// Rust visitor carries only ControlFlow: a future visitor port with IO errors must route them through the caller's
/// CollectionVisit.Failed handling, not its kept Break failure. No current Kotlin visitor throws IOException:
/// LocalDiscussionStore.kt:405-413 maps read IO to Failed, and GitCliHistoryProvider.kt:212-270 contains commit IO.
/// Its three callers: DiscussionReparser.kt:74-91 (`reparseRoot`),
/// DiscussionBoot.kt:105-111 (`reconcilePuts`) and DiscussionReads.kt:536-548 (the private `visit`), which serves
/// `pageFiles` (:383-417, whose marker read throws) and `rootFiles` (:449-458, whose visitor never throws). Here the
/// visitor keeps its failure and returns `ControlFlow::Break(())`; the store stops at once and returns `Visited` with the
/// count so far. The caller then reports the failure it kept, not that value, and skips all the work after the visit,
/// as Kotlin's uncaught visitor throw did: the walk-result check and row sweep of DiscussionReparser.kt:92-106, the
/// trailing batch and walk-result check of DiscussionBoot.kt:112-124, and DiscussionReads.kt:549-555 with `pageFiles`'
/// summary pass (:418-437). A returned CollectionVisit.Failed follows each caller's result handling instead:
/// DiscussionBoot still runs its trailing batch, then marks the root unsynced. `DiscussionReads::visit` preserves
/// its visitor failure separately.
///
/// Before returning `RootStoreError::Unavailable` for a vanished root, adapters must mark it unavailable with
/// `UnavailableCause::Vanished` in the shared `RootAvailability` (LocalDiscussionStore.kt:962-965,
/// DiscussionModule.kt:78). The reparse executor relies on that state to stop recovery polling.
// hazard 11: Kotlin throws `RootUnavailable` from every method when the root vanishes (LocalDiscussionStore.kt:962-965).
// These callers tell it apart by type and rethrow it, answer Unknown or mark the root unavailable:
// DiscussionReparser.kt:37, :80, :108 and :140, DiscussionReads.kt:140, :204, :388, :527 and :539, AnchorMatches.kt:107,
// AnchorPrecompute.kt:150 (around the marker read at :269) and DiscussionWriter.kt:517, :537, :573 and :595.
// DiscussionFullReads and SyncedDiscussionIndex (`publish`, :23) catch nothing and pass it on. The RootUnavailable catches
// at DiscussionReads.kt:97, :164 and :503 wrap only rows reads, so nothing from the store reaches them. Here it is
// `RootStoreError::Unavailable`. DiscussionBoot has no typed catch: its catch-all (DiscussionBoot.kt:66-73) takes it,
// including the one `reparseRoot` rethrows (:59), and marks the root unsynced, as it does other exceptions such as the
// `IOException` of `sweepBootResidue` (LocalDiscussionStore.kt:327-328).
pub trait DiscussionStore: Send + Sync {
    fn visit(
        &self,
        root: &RootName,
        visitor: &mut dyn FnMut(&DiscussionId, bool) -> ControlFlow<()>,
    ) -> Result<CollectionVisit, RootStoreError>;

    fn stamp(&self, root: &RootName, id: &DiscussionId) -> Result<Option<Stamp>, RootStoreError>;

    /// Kotlin defaults `min_age` to 24 hours; its one caller (DiscussionBoot.kt:53) passes that explicitly. A std
    /// `Duration` cannot be negative, which LocalDiscussionStore.kt:324 requires.
    fn sweep_boot_residue(
        &self,
        root: &RootName,
        now: OffsetDateTime,
        min_age: Duration,
    ) -> Result<Vec<BootTombstone>, RootStoreError>;

    fn tombstone_bytes(
        &self,
        _root: &RootName,
        _tombstone: &Tombstone,
    ) -> Result<Option<Vec<u8>>, RootStoreError> {
        Ok(None)
    }

    /// Reads every entry, or only the named ones when `only` is given.
    // hazard 3: Kotlin `Set` keeps insertion order. The store only tests membership (LocalDiscussionStore.kt:453-471);
    // `IndexSet` keeps the order anyway.
    fn read(
        &self,
        root: &RootName,
        id: &DiscussionId,
        only: Option<&IndexSet<EntryName>>,
    ) -> Result<EntriesRead, RootStoreError>;

    fn list_entries(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<EntryListing, RootStoreError>;

    /// Read a name already validated by a membership scan, with the same path and entry guards as `read`.
    // hazard 3: Kotlin passes `setOf(name)`, a one-element set, so its order cannot matter.
    fn read_known_entry(
        &self,
        root: &RootName,
        id: &DiscussionId,
        name: &EntryName,
    ) -> Result<EntriesRead, RootStoreError> {
        self.read(root, id, Some(&IndexSet::from([name.clone()])))
    }

    fn create_files(
        &self,
        root: &RootName,
        id: &DiscussionId,
        puts: Vec<EntryPut>,
    ) -> Result<StoreWrite, RootStoreError>;

    fn replace(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
        bytes: &[u8],
    ) -> Result<StoreWrite, RootStoreError>;

    fn purge(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
    ) -> Result<StoreWrite, RootStoreError>;

    fn restore(&self, root: &RootName, tombstone: &Tombstone)
    -> Result<StoreWrite, RootStoreError>;

    fn discard(&self, root: &RootName, tombstone: &Tombstone)
    -> Result<StoreWrite, RootStoreError>;
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum EntryListing {
    Absent,
    Failed { cause: String },
    Symlinked { entry: String },
    TooMany { count: i32 },
    Present(Present),
}

/// Kotlin `EntryListing.Present`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Present {
    pub marker_present: bool,
    pub comments: Vec<Comment>,
    pub comment_count: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EntryVersion {
    pub token: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EntryPath {
    pub id: DiscussionId,
    pub name: EntryName,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Tombstone {
    pub entry: EntryPath,
    pub file_name: String,
}

// hazard 13: a Kotlin plain class, so equality is identity; no `PartialEq` is derived.
#[derive(Debug)]
pub struct EntryPut {
    pub name: EntryName,
    pub bytes: Vec<u8>,
}

/// One entry as the store read it. Its bytes can be taken once, so a reader that folds many entries holds each body
/// only while it decodes it.
// hazard 13: a Kotlin plain class, so equality is identity (DiscussionWriter.kt:398 compares with `===`); no
// `PartialEq` is derived.
#[derive(Debug)]
pub struct RawEntry {
    pub name: EntryName,
    bytes: Option<Vec<u8>>,
    pub version: EntryVersion,
    pub complete: bool,
    pub failure_detail: Option<String>,
}

impl RawEntry {
    pub fn new(
        name: EntryName,
        bytes: Vec<u8>,
        version: EntryVersion,
        complete: bool,
        failure_detail: Option<String>,
    ) -> Self {
        Self {
            name,
            bytes: Some(bytes),
            version,
            complete,
            failure_detail,
        }
    }

    /// Returns the bytes and drops this entry's hold on them.
    // hazard 11: Kotlin's `checkNotNull` throws IllegalStateException on a second take. It marks a bug, so this panics
    // with the same message.
    pub fn take(&mut self) -> Vec<u8> {
        self.bytes
            .take()
            .expect("entry bytes were already consumed")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CollectionVisit {
    Absent,
    Symlinked,
    Failed { cause: String },
    Visited { count: i32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct BootTombstone {
    pub tombstone: Tombstone,
    pub target_missing: bool,
}

// hazard 13: `RawEntry` has identity equality in Kotlin, so this derives neither `PartialEq` nor `Clone`.
#[derive(Debug)]
pub enum EntriesRead {
    Absent,
    Symlinked(Symlinked),
    Failed {
        cause: String,
    },
    TooMany(TooMany),
    Present {
        entries: Vec<RawEntry>,
        comment_count: i32,
    },
}

/// Kotlin `EntriesRead.Symlinked`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Symlinked {
    pub entry: String,
}

/// Kotlin `EntriesRead.TooMany`: the listing count and the marker, read so its page id can still be reported.
#[derive(Debug)]
pub struct TooMany {
    pub count: i32,
    pub marker: Option<RawEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreWrite {
    Written(Written),
    Exists,
    Missing,
    Mismatch { current: Option<EntryVersion> },
    Refused(Refused),
    Failed(Failed),
}

/// Kotlin `StoreWrite.Written`.
// hazard 3: Kotlin `Map` here is the store's `linkedMapOf` (LocalDiscussionStore.kt:570). Callers only look names up
// (DiscussionWriter.kt:549, :560), but the order shows in logged results; `IndexMap` keeps it, and its equality ignores
// order as Kotlin's does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub versions: IndexMap<EntryName, EntryVersion>,
    pub tombstone: Option<Tombstone>,
}

/// Kotlin `StoreWrite.Refused`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Refused {
    pub reason: String,
}

/// Kotlin `StoreWrite.Failed`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Failed {
    pub cause: String,
    pub residual: bool,
}
