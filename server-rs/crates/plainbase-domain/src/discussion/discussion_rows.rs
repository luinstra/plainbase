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
/// A SQL failure is a [`DiscussionPersistenceFailure`], including the `SQLException` guards on a bad stored page id,
/// page path or entry name (JdbcDiscussionRows.kt:283, :284, :300). The five reads that decode a stored root name or
/// discussion id (`row`, `entry`, `on_page_raw`, `ids`, `rows_after`) return [`RowReadError`], whose `Decode` variant
/// is Kotlin's `IllegalArgumentException` from `RootName.require` or `DiscussionId.require` (JdbcDiscussionRows.kt:93,
/// :278-279, :298-299), raised outside the SQL wrappers. Callers route the two apart.
// hazard 11: Kotlin throws `DiscussionPersistenceFailure` for a SQL failure (DiscussionDb.kt:186-190). Callers contain
// it: SyncedDiscussionIndex.kt:38-41 as `DiscussionReadFailed` after marking the root unsynced, DiscussionReads.kt:102-104
// and :512-514 and AnchorMatches.kt:62-65 and :91-95 by marking the root unsynced, and AnchorPrecompute.kt:156-157 by
// marking the root unsynced. DiscussionReparser.kt:39-40 and :142-143 rethrow persistence failures from one-discussion
// work, while reparseRoot's catch-all (:113-116) maps both persistence and decode failures to Failed. Decode failures
// also reach AnchorPrecompute.kt:158-159's retry and DiscussionReads' unsynced catches, including :169-171 (page rows)
// and :224-226 (detail row).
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

impl dyn DiscussionRows + '_ {
    /// Kotlin `writing`: runs `block` under the write lock and returns its result. A failure of the lock call itself
    /// becomes `E` through `From<DiscussionPersistenceFailure>`.
    pub fn writing<T, E: From<DiscussionPersistenceFailure>>(
        &self,
        block: impl FnOnce(&mut dyn DiscussionRowWriter) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut outcome = None;
        self.write(Box::new(|writer| outcome = Some(block(writer))))?;
        outcome.expect("DiscussionRows::write returned without calling its body")
    }

    /// Kotlin `tryWriting`: `Ok(None)` without running `block` when another writer holds the lock.
    pub fn try_writing<T, E: From<DiscussionPersistenceFailure>>(
        &self,
        block: impl FnOnce(&mut dyn DiscussionRowWriter) -> Result<T, E>,
    ) -> Result<Option<T>, E> {
        let mut outcome = None;
        if !self.try_write(Box::new(|writer| outcome = Some(block(writer))))? {
            return Ok(None);
        }
        outcome
            .expect("DiscussionRows::try_write reported a run without calling its body")
            .map(Some)
    }
}

/// The writes a `DiscussionRows` body may make. Handed out bound to the open write connection, so, as the
/// repositories a unit of work hands out, it has no `Send + Sync` supertrait.
pub trait DiscussionRowWriter {
    fn truncate(&mut self) -> Result<(), DiscussionPersistenceFailure>;

    /// Applies `update`. `stamp` is stored only when it is not racy.
    // hazard 11: Kotlin's JDBC writer throws IllegalStateException for `RowUpdate.Unknown` (JdbcDiscussionRows.kt:137).
    // Both Kotlin callers refuse an Unknown update before applying it (SyncedDiscussionIndex.kt:26,
    // DiscussionReparser.kt:134), so the throw marks a bug.
    fn apply(
        &mut self,
        root: &RootName,
        id: &DiscussionId,
        update: &RowUpdate,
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
            _: &RowUpdate,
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
    }

    impl DiscussionRows for LockedRows {
        fn write(&self, body: RowWriterBody<'_>) -> Result<(), DiscussionPersistenceFailure> {
            body(&mut *self.writer.lock().unwrap());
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
    fn writing_returns_the_body_result_and_try_writing_skips_a_busy_lock() {
        let free = LockedRows {
            writer: Mutex::new(Recorded::default()),
            busy: false,
        };
        let rows: &dyn DiscussionRows = &free;
        // `RowReadError` stands for any caller error that a persistence failure converts into.
        let written: Result<usize, RowReadError> = rows.writing(|writer| {
            writer.truncate()?;
            Ok(7)
        });
        assert_eq!(written.unwrap(), 7);
        let tried: Result<Option<&str>, RowReadError> = rows.try_writing(|writer| {
            writer.truncate()?;
            Ok("ran")
        });
        assert_eq!(tried.unwrap(), Some("ran"));
        let failed: Result<(), RowReadError> =
            rows.writing(|_| Err(RowReadError::Decode("body failure".into())));
        assert_eq!(failed.unwrap_err().to_string(), "body failure");
        assert_eq!(free.writer.lock().unwrap().truncated, 2);

        let held = LockedRows {
            writer: Mutex::new(Recorded::default()),
            busy: true,
        };
        let rows: &dyn DiscussionRows = &held;
        let skipped: Result<Option<()>, DiscussionPersistenceFailure> =
            rows.try_writing(|writer| writer.truncate());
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

    // Not in the Kotlin suite. Kotlin's `Stamp(value)` defaults `racy` to false (DiscussionRows.kt:7).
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
}
