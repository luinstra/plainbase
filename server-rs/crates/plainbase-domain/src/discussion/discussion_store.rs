//! The filesystem port for a discussion's raw files, and the results it reports.

use std::ops::ControlFlow;
use std::time::Duration;

use indexmap::{IndexMap, IndexSet};
use time::OffsetDateTime;

use super::{Comment, DiscussionId, EntryName, Stamp};
use crate::root::RootName;
use crate::service::RootStoreError;

/// Filesystem-facing port for the raw files that remain authoritative for a discussion.
///
/// `visit` hands each discussion directory to the visitor, with `true` for a symbolic link.
/// `Ok(ControlFlow::Continue(()))` continues the walk. `Ok(ControlFlow::Break(()))` stops
/// immediately and returns `Ok(CollectionVisit::Visited { count })` with the count so far.
/// `Err(error)` stops the walk and returns `Ok(CollectionVisit::Failed { cause })`,
/// with the error's message as the cause. The local adapter also maps walk IO failures to `Failed`.
///
/// Current visitors retain their read and commit failures and return `Ok(ControlFlow::Break(()))`.
/// The caller reports the retained failure first. It skips the reparser's walk-result check and row sweep,
/// boot's trailing batch and walk-result check, or the reads' walk-result handling and page-files summary.
/// An ordinary `CollectionVisit::Failed` follows walk-result handling. DiscussionBoot still runs its
/// trailing batch, then marks the root unsynced. DiscussionReads::visit preserves its visitor failure
/// separately. The page-files visitor can fail while reading a marker. The root-files visitor never fails.
///
/// Before returning RootStoreError::Unavailable for a vanished root, adapters must mark it unavailable with
/// UnavailableCause::Vanished in shared RootAvailability. The reparse executor uses that state to stop recovery polling.
// Every method can report root unavailability. DiscussionReparser, DiscussionReads, AnchorMatches,
// AnchorPrecompute and DiscussionWriter distinguish it from other failures: they propagate it, answer Unknown
// or mark the root unavailable. DiscussionFullReads and SyncedDiscussionIndex::publish propagate it unchanged.
// DiscussionReads' typed row-read catches do not handle store failures. DiscussionBoot contains all per-root
// failures, including reparse failures and sweep_boot_residue IO, and marks the root unsynced.
pub trait DiscussionStore: Send + Sync {
    fn visit(
        &self,
        root: &RootName,
        visitor: &mut dyn FnMut(&DiscussionId, bool) -> std::io::Result<ControlFlow<()>>,
    ) -> Result<CollectionVisit, RootStoreError>;

    fn stamp(&self, root: &RootName, id: &DiscussionId) -> Result<Option<Stamp>, RootStoreError>;

    /// DiscussionBoot passes 24 hours as min_age. Duration enforces
    /// the local store's nonnegative-age requirement.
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
    // The local store only tests membership; IndexSet also keeps the caller's insertion order.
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
    // A one-element set, so its order cannot matter.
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

/// A listed discussion: whether its marker exists, its comment entries and their count.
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

// Entries to write are never compared by content, so no `PartialEq` is derived.
#[derive(Debug)]
pub struct EntryPut {
    pub name: EntryName,
    pub bytes: Vec<u8>,
}

/// One entry as the store read it. Its bytes can be taken once, so a reader that folds many entries holds each body
/// only while it decodes it.
// The writer compares raw entries by identity, so content equality is deliberately not derived.
#[derive(Debug)]
pub struct RawEntry {
    pub name: EntryName,
    bytes: Option<Vec<u8>>,
    pub version: EntryVersion,
    pub complete: bool,
    pub failure_detail: Option<String>,
}

/// The bytes of a raw entry can only be taken once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("entry bytes were already consumed")]
pub struct EntryBytesConsumed;

impl From<EntryBytesConsumed> for RootStoreError {
    fn from(error: EntryBytesConsumed) -> Self {
        Self::Other(Box::new(error))
    }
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
    pub fn take(&mut self) -> Result<Vec<u8>, EntryBytesConsumed> {
        self.bytes.take().ok_or(EntryBytesConsumed)
    }
}

#[cfg(test)]
mod raw_entry_tests {
    use super::*;

    #[test]
    fn taking_entry_bytes_twice_returns_error() {
        let mut entry = RawEntry::new(
            EntryName::Marker,
            b"marker".to_vec(),
            EntryVersion {
                token: String::new(),
            },
            true,
            None,
        );
        assert_eq!(entry.take().unwrap(), b"marker");
        let error = entry.take().unwrap_err();
        assert_eq!(error, EntryBytesConsumed);
        assert_eq!(error.to_string(), "entry bytes were already consumed");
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

// `RawEntry` derives neither `PartialEq` nor `Clone`, so neither does this.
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

/// The read met a symbolic link, named by `entry`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Symlinked {
    pub entry: String,
}

/// Too many entries: the listing count and the marker, read so its page id can still be reported.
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

/// A completed write: the new version of each written entry, and its tombstone if one was left.
// Preserve version insertion order because it appears in logged results, although the writer only looks up
// names. Equality ignores order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub versions: IndexMap<EntryName, EntryVersion>,
    pub tombstone: Option<Tombstone>,
}

/// The store refused the write, with its reason.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Refused {
    pub reason: String,
}

/// The write failed.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Failed {
    pub cause: String,
    pub residual: bool,
}
