//! Port of `server/src/main/kotlin/com/plainbase/domain/discussion/DiscussionRows.kt`.

use std::error::Error;

use super::{AnchorMatch, DiscussionId, DiscussionPersistenceFailure, EntryName};
use crate::content::TreePath;
use crate::page::PageId;
use crate::root::RootName;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Stamp {
    pub value: String,
    pub racy: bool,
}

impl Stamp {
    /// The Kotlin constructor with `racy` left out: a stamp is not racy unless the store says so.
    pub fn new(value: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            racy: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiscussionRow {
    pub root: RootName,
    pub id: DiscussionId,
    pub state: String,
    pub reason: Option<String>,
    pub stamp: Option<Stamp>,
    pub page_id: Option<PageId>,
    pub page_path: Option<TreePath>,
    pub status: Option<String>,
    pub anchor_kind: Option<String>,
    pub anchor_hash: Option<String>,
    pub starter_key: Option<String>,
    pub created: Option<i64>,
    pub updated: Option<i64>,
    pub comment_count: i32,
    pub starter_kind: Option<String>,
    pub starter_label: Option<String>,
    pub quote_preview: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EntryRow {
    pub root: RootName,
    pub id: DiscussionId,
    pub name: EntryName,
    pub sha256: String,
    pub version: String,
    pub author_key: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CachedMatch {
    pub anchor_hash: String,
    pub page_hash: String,
    pub r#match: AnchorMatch,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DiscussionRowData {
    pub state: String,
    pub reason: Option<String>,
    pub page_id: Option<PageId>,
    pub page_path: Option<TreePath>,
    pub status: Option<String>,
    pub anchor_kind: Option<String>,
    pub anchor_hash: Option<String>,
    pub starter_key: Option<String>,
    pub created: Option<i64>,
    pub updated: Option<i64>,
    pub comment_count: i32,
    pub starter_kind: Option<String>,
    pub starter_label: Option<String>,
    pub quote_preview: Option<String>,
}

impl DiscussionRowData {
    /// The Kotlin constructor with every defaulted parameter left out: all of them `None`, `comment_count` 0.
    pub fn new(state: impl Into<String>) -> Self {
        Self {
            state: state.into(),
            reason: None,
            page_id: None,
            page_path: None,
            status: None,
            anchor_kind: None,
            anchor_hash: None,
            starter_key: None,
            created: None,
            updated: None,
            comment_count: 0,
            starter_kind: None,
            starter_label: None,
            quote_preview: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RowUpdate {
    Delete,
    Unknown { cause: String },
    Failed { reason: String },
    // Boxed because a row is far larger than the other variants (clippy `large_enum_variant`).
    Upsert(Box<Upsert>),
}

/// A borrowed row update that is known and can be applied.
#[derive(Debug)]
pub struct ApplicableUpdate<'a>(&'a RowUpdate);

impl<'a> TryFrom<&'a RowUpdate> for ApplicableUpdate<'a> {
    type Error = &'a str;

    fn try_from(update: &'a RowUpdate) -> Result<Self, Self::Error> {
        match update {
            RowUpdate::Unknown { cause } => Err(cause),
            RowUpdate::Delete | RowUpdate::Failed { .. } | RowUpdate::Upsert(_) => Ok(Self(update)),
        }
    }
}

impl<'a> ApplicableUpdate<'a> {
    pub fn as_update(&self) -> &'a RowUpdate {
        self.0
    }
}

/// Kotlin `RowUpdate.Upsert`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Upsert {
    pub row: DiscussionRowData,
    pub entries: Vec<EntryRowData>,
}

impl RowUpdate {
    /// The row state this update writes, or `None` when it writes no row.
    pub fn state(&self) -> Option<&str> {
        match self {
            RowUpdate::Delete | RowUpdate::Unknown { .. } => None,
            RowUpdate::Failed { .. } => Some("failed"),
            RowUpdate::Upsert(upsert) => Some(&upsert.row.state),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EntryRowData {
    pub name: EntryName,
    pub sha256: String,
    pub version: String,
    pub author_key: String,
}

/// A body for [`DiscussionRows::write`] and [`DiscussionRows::try_write`].
pub type RowWriterBody<'a> = Box<dyn FnOnce(&mut dyn DiscussionRowWriter) + 'a>;

/// The derived discussions.db rows. Callers write through `writing` and `try_writing` on `dyn DiscussionRows`, which
/// return the body's own result.
///
/// A SQL failure is a [`DiscussionPersistenceFailure`], including invalid stored page IDs, page paths and
/// entry names. The five reads that decode stored root names or discussion IDs (row, entry, on_page_raw,
/// ids, rows_after) return [`RowReadError`]. Its Decode variant preserves validation errors raised outside
/// SQL wrappers, so callers can route them separately.
// SyncedDiscussionIndex marks the root unsynced and reports DiscussionReadFailed on persistence failure.
// DiscussionReads, AnchorMatches and AnchorPrecompute also mark it unsynced. Single-discussion reparsing
// propagates persistence errors; root reparsing maps both persistence and decode errors to Failed.
// Decode errors also trigger AnchorPrecompute's retry and DiscussionReads' unsynced handling, including
// page-row and detail-row reads.
pub trait DiscussionRows: Send + Sync {
    /// Waits for the write lock, calls `body` once with the writer, then releases the lock. Kotlin's `writing` is the
    /// lock plus SQL-failure mapping, not a transaction: each writer method opens its own.
    fn write(&self, body: RowWriterBody<'_>) -> Result<(), DiscussionPersistenceFailure>;

    /// Like `write`, but returns `Ok(false)` without calling `body` when another writer holds the lock.
    fn try_write(&self, body: RowWriterBody<'_>) -> Result<bool, DiscussionPersistenceFailure>;

    fn page_count(
        &self,
        root: &RootName,
        page_id: PageId,
    ) -> Result<i32, DiscussionPersistenceFailure>;

    fn row(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<Option<DiscussionRow>, RowReadError>;

    fn entry(
        &self,
        root: &RootName,
        id: &DiscussionId,
        name: &EntryName,
    ) -> Result<Option<EntryRow>, RowReadError>;

    fn on_page_raw(
        &self,
        root: &RootName,
        page_id: PageId,
        path: &TreePath,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<Vec<DiscussionRow>, RowReadError>;

    fn ids(
        &self,
        root: &RootName,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<Vec<DiscussionId>, RowReadError>;

    fn rows_after(
        &self,
        root: &RootName,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<Vec<DiscussionRow>, RowReadError>;

    fn cached(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<Option<CachedMatch>, DiscussionPersistenceFailure>;
}

/// A failed decoding read of discussions.db: a SQL failure, or a stored root name or discussion id that no longer
/// parses.
#[derive(Debug, thiserror::Error)]
pub enum RowReadError {
    #[error(transparent)]
    Persistence(#[from] DiscussionPersistenceFailure),
    /// The `RootNameError` or `DiscussionIdError` from a stored value.
    #[error(transparent)]
    Decode(Box<dyn Error + Send + Sync>),
}

/// The rows adapter reported a successful write without invoking the body.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RowBodyNotRun {
    #[error("DiscussionRows::write returned without calling its body")]
    Write,
    #[error("DiscussionRows::try_write reported a run without calling its body")]
    TryWrite,
}

/// A lock or body failure, or an adapter that failed to run the body.
#[derive(Debug, thiserror::Error)]
pub enum RowWriteError<E> {
    #[error(transparent)]
    Failed(E),
    #[error(transparent)]
    BodyNotRun(#[from] RowBodyNotRun),
}

impl dyn DiscussionRows + '_ {
    /// Runs `block` under the write lock. A lock failure becomes `RowWriteError::Failed(E)`
    /// through `From<DiscussionPersistenceFailure>`. A successful write that skips the block
    /// returns `RowWriteError::BodyNotRun`.
    pub fn writing<T, E: From<DiscussionPersistenceFailure>>(
        &self,
        block: impl FnOnce(&mut dyn DiscussionRowWriter) -> Result<T, E>,
    ) -> Result<T, RowWriteError<E>> {
        let mut outcome = None;
        self.write(Box::new(|writer| outcome = Some(block(writer))))
            .map_err(|failure| RowWriteError::Failed(E::from(failure)))?;
        outcome
            .ok_or(RowBodyNotRun::Write)?
            .map_err(RowWriteError::Failed)
    }

    /// Kotlin `tryWriting`: `Ok(None)` without running `block` when another writer holds the lock.
    pub fn try_writing<T, E: From<DiscussionPersistenceFailure>>(
        &self,
        block: impl FnOnce(&mut dyn DiscussionRowWriter) -> Result<T, E>,
    ) -> Result<Option<T>, RowWriteError<E>> {
        let mut outcome = None;
        if !self
            .try_write(Box::new(|writer| outcome = Some(block(writer))))
            .map_err(|failure| RowWriteError::Failed(E::from(failure)))?
        {
            return Ok(None);
        }
        outcome
            .ok_or(RowBodyNotRun::TryWrite)?
            .map(Some)
            .map_err(RowWriteError::Failed)
    }
}

/// The writes a `DiscussionRows` body may make. Handed out bound to the open write connection, so, as the
/// repositories a unit of work hands out, it has no `Send + Sync` supertrait.
pub trait DiscussionRowWriter {
    fn truncate(&mut self) -> Result<(), DiscussionPersistenceFailure>;

    /// Applies a known update. `stamp` is stored only when it is not racy.
    // The conversion refuses unknown observations before they reach the writer.
    fn apply(
        &mut self,
        root: &RootName,
        id: &DiscussionId,
        update: ApplicableUpdate<'_>,
        stamp: Option<&Stamp>,
        drop_match: bool,
    ) -> Result<(), DiscussionPersistenceFailure>;

    fn store_match(
        &mut self,
        root: &RootName,
        id: &DiscussionId,
        anchor_hash: &str,
        page_hash: &str,
        r#match: &AnchorMatch,
    ) -> Result<(), DiscussionPersistenceFailure>;
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    // Not in the Kotlin suite.
    #[test]
    fn ports_are_object_safe_and_send_sync() {
        fn assert_send_sync<T: ?Sized + Send + Sync>() {}
        assert_send_sync::<dyn DiscussionRows>();
        let _unused: Option<Box<dyn DiscussionRowWriter>> = None;
    }

    #[derive(Default)]
    struct Recorded {
        truncated: usize,
    }

    impl DiscussionRowWriter for Recorded {
        fn truncate(&mut self) -> Result<(), DiscussionPersistenceFailure> {
            self.truncated += 1;
            Ok(())
        }

        fn apply(
            &mut self,
            _: &RootName,
            _: &DiscussionId,
            _: ApplicableUpdate<'_>,
            _: Option<&Stamp>,
            _: bool,
        ) -> Result<(), DiscussionPersistenceFailure> {
            Ok(())
        }

        fn store_match(
            &mut self,
            _: &RootName,
            _: &DiscussionId,
            _: &str,
            _: &str,
            _: &AnchorMatch,
        ) -> Result<(), DiscussionPersistenceFailure> {
            Ok(())
        }
    }

    /// Holds one writer; `busy` makes `try_write` find the lock taken.
    struct LockedRows {
        writer: Mutex<Recorded>,
        busy: bool,
        skip_body: bool,
    }

    impl DiscussionRows for LockedRows {
        fn write(&self, body: RowWriterBody<'_>) -> Result<(), DiscussionPersistenceFailure> {
            if !self.skip_body {
                body(&mut *self.writer.lock().unwrap());
            }
            Ok(())
        }

        fn try_write(&self, body: RowWriterBody<'_>) -> Result<bool, DiscussionPersistenceFailure> {
            if self.busy {
                return Ok(false);
            }
            self.write(body)?;
            Ok(true)
        }

        fn page_count(&self, _: &RootName, _: PageId) -> Result<i32, DiscussionPersistenceFailure> {
            Ok(0)
        }

        fn row(
            &self,
            _: &RootName,
            _: &DiscussionId,
        ) -> Result<Option<DiscussionRow>, RowReadError> {
            Ok(None)
        }

        fn entry(
            &self,
            _: &RootName,
            _: &DiscussionId,
            _: &EntryName,
        ) -> Result<Option<EntryRow>, RowReadError> {
            Ok(None)
        }

        fn on_page_raw(
            &self,
            _: &RootName,
            _: PageId,
            _: &TreePath,
            _: Option<&DiscussionId>,
            _: i32,
        ) -> Result<Vec<DiscussionRow>, RowReadError> {
            Ok(Vec::new())
        }

        fn ids(
            &self,
            _: &RootName,
            _: Option<&DiscussionId>,
            _: i32,
        ) -> Result<Vec<DiscussionId>, RowReadError> {
            Ok(Vec::new())
        }

        fn rows_after(
            &self,
            _: &RootName,
            _: Option<&DiscussionId>,
            _: i32,
        ) -> Result<Vec<DiscussionRow>, RowReadError> {
            Ok(Vec::new())
        }

        fn cached(
            &self,
            _: &RootName,
            _: &DiscussionId,
        ) -> Result<Option<CachedMatch>, DiscussionPersistenceFailure> {
            Ok(None)
        }
    }

    // Not in the Kotlin suite.
    #[test]
    fn write_success_without_running_the_body_returns_error() {
        let rows: &dyn DiscussionRows = &LockedRows {
            writer: Mutex::default(),
            busy: false,
            skip_body: true,
        };
        let error = rows
            .writing(|_| Ok::<_, DiscussionPersistenceFailure>(()))
            .unwrap_err();
        assert!(matches!(
            error,
            RowWriteError::BodyNotRun(RowBodyNotRun::Write)
        ));
        assert_eq!(
            error.to_string(),
            "DiscussionRows::write returned without calling its body"
        );
    }

    #[test]
    fn try_write_success_without_running_the_body_returns_error() {
        let rows: &dyn DiscussionRows = &LockedRows {
            writer: Mutex::default(),
            busy: false,
            skip_body: true,
        };
        let error = rows
            .try_writing(|_| Ok::<_, DiscussionPersistenceFailure>(()))
            .unwrap_err();
        assert!(matches!(
            error,
            RowWriteError::BodyNotRun(RowBodyNotRun::TryWrite)
        ));
        assert_eq!(
            error.to_string(),
            "DiscussionRows::try_write reported a run without calling its body"
        );
    }

    #[test]
    fn writing_returns_the_body_result_and_try_writing_skips_a_busy_lock() {
        let free = LockedRows {
            writer: Mutex::new(Recorded::default()),
            busy: false,
            skip_body: false,
        };
        let rows: &dyn DiscussionRows = &free;
        // `RowReadError` stands for any caller error that a persistence failure converts into.
        let written = rows.writing(|writer| {
            writer.truncate()?;
            Ok::<_, RowReadError>(7)
        });
        assert_eq!(written.unwrap(), 7);
        let tried = rows.try_writing(|writer| {
            writer.truncate()?;
            Ok::<_, RowReadError>("ran")
        });
        assert_eq!(tried.unwrap(), Some("ran"));
        let failed = rows.writing(|_| Err::<(), _>(RowReadError::Decode("body failure".into())));
        assert_eq!(failed.unwrap_err().to_string(), "body failure");
        assert_eq!(free.writer.lock().unwrap().truncated, 2);

        let held = LockedRows {
            writer: Mutex::new(Recorded::default()),
            busy: true,
            skip_body: false,
        };
        let rows: &dyn DiscussionRows = &held;
        let skipped = rows.try_writing(|writer| writer.truncate());
        assert_eq!(skipped.unwrap(), None);
        assert_eq!(held.writer.lock().unwrap().truncated, 0);
    }

    // Not in the Kotlin suite.
    #[test]
    fn a_persistence_failure_converts_to_the_persistence_variant_and_keeps_its_cause() {
        let failure = DiscussionPersistenceFailure::new(std::io::Error::other("disk I/O error"));
        let read = RowReadError::from(failure);
        assert!(matches!(read, RowReadError::Persistence(_)));
        assert_eq!(read.to_string(), "discussion persistence failed");
        assert_eq!(
            read.source().map(ToString::to_string).as_deref(),
            Some("disk I/O error")
        );
    }

    // A stamp defaults to not racy.
    #[test]
    fn new_leaves_the_stamp_not_racy_as_the_kotlin_default_does() {
        assert_eq!(
            Stamp::new("sha256:ab"),
            Stamp {
                value: "sha256:ab".to_owned(),
                racy: false
            }
        );
    }

    // Not in the Kotlin suite.
    #[test]
    fn a_row_update_states_the_row_it_writes() {
        assert_eq!(RowUpdate::Delete.state(), None);
        assert_eq!(
            RowUpdate::Unknown {
                cause: "disk fault".to_owned()
            }
            .state(),
            None
        );
        assert_eq!(
            RowUpdate::Failed {
                reason: "x".to_owned()
            }
            .state(),
            Some("failed")
        );
        let upsert = RowUpdate::Upsert(Box::new(Upsert {
            row: DiscussionRowData::new("incomplete"),
            entries: Vec::new(),
        }));
        assert_eq!(upsert.state(), Some("incomplete"));
    }

    #[test]
    fn applicable_update_refuses_unknown_and_accepts_every_known_variant() {
        let unknown = RowUpdate::Unknown {
            cause: "read failed".to_owned(),
        };
        assert_eq!(
            ApplicableUpdate::try_from(&unknown).map(|update| update.as_update()),
            Err("read failed")
        );
        for update in [
            RowUpdate::Delete,
            RowUpdate::Failed {
                reason: "invalid marker".to_owned(),
            },
            RowUpdate::Upsert(Box::new(Upsert {
                row: DiscussionRowData::new("ok"),
                entries: Vec::new(),
            })),
        ] {
            assert_eq!(
                ApplicableUpdate::try_from(&update).map(|applicable| applicable.as_update()),
                Ok(&update)
            );
        }
    }
}
