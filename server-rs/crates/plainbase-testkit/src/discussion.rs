//! Discussion storage and reparse fixtures.

use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::compat::Clock;
use plainbase_domain::content::{ContentRead, ContentStore, TreePath};
use plainbase_domain::discussion::{
    Actor, Anchor, AnchorMatch, AnchorSelection, ApplicableUpdate, Author, AuthorKind, CachedMatch,
    CommentId, CommentIdError, DiscussionCodec, DiscussionId, DiscussionIdError, DiscussionIndex,
    DiscussionPersistenceFailure, DiscussionRecord, DiscussionRecordFields, DiscussionRow,
    DiscussionRowWriter, DiscussionRows, DiscussionStatus, DiscussionStore, EntryName, EntryPut,
    EntryRow, FrontmatterExtras, PageRef, Quote, QuoteCapture, RowReadError, RowUpdate,
    RowWriterBody, Stamp, StoreWrite,
};
use plainbase_domain::history::HistoryProvider;
use plainbase_domain::page::{IndexedPage, PageId, PageIndex};
use plainbase_domain::principal::{DiscussionGrant, SubjectKey};
use plainbase_domain::root::{RootAvailability, RootName};
use plainbase_domain::service::{
    AddComment, Alarm, AlarmAction, AnchorPrecompute, AnchorPrecomputePorts, CitationFactory,
    ClearHook, ContentWriteMonitor, DiscussionCommand, DiscussionFullReads, DiscussionIdProvider,
    DiscussionReads, DiscussionRefusal, DiscussionReparseExecutor, DiscussionReparseExecutorPorts,
    DiscussionReparser, DiscussionSyncState, DiscussionWriteOutcome, DiscussionWriter,
    DiscussionWriterPorts, ReparseOutcome, ServiceError, Start, SyncedDiscussionIndex,
};
use plainbase_fs::{LocalContentStore, LocalDiscussionStore};
use plainbase_git::NoOpHistoryProvider;
use plainbase_store::discussion::{DiscussionDb, SqliteDiscussionRows};
use tempfile::TempDir;
use time::{Date, Month, OffsetDateTime};

use crate::index::{IndexHarness, IndexHarnessOptions};

/// A published real index with discussion files and their own derived database.
pub struct PrecomputeWorld {
    /// The indexed and discussion-enabled root name.
    pub root: RootName,
    /// The indexed content directory.
    pub root_path: PathBuf,
    /// The initial full publication, retained for tests that supersede it.
    pub snapshot: Arc<PageIndex>,
    /// The same content adapter that the index builder reads.
    pub content: Arc<dyn ContentStore>,
    /// The authoritative local discussion files.
    pub discussions: Arc<LocalDiscussionStore>,
    /// The real derived rows and anchor-match cache.
    pub rows: Arc<SqliteDiscussionRows>,
    /// The shared permit for reads from the local discussion store.
    pub full_reads: Arc<DiscussionFullReads>,
    /// The root's derived-data health state.
    pub sync: Arc<DiscussionSyncState>,
    /// Publishes the derived rows from authoritative files.
    pub synced: SyncedDiscussionIndex,
    db: Arc<DiscussionDb>,
    harness: Option<IndexHarness>,
    temp_dir: Option<TempDir>,
}

impl fmt::Debug for PrecomputeWorld {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PrecomputeWorld")
            .field("root", &self.root)
            .field("root_path", &self.root_path)
            .finish_non_exhaustive()
    }
}

impl PrecomputeWorld {
    /// Seeds and publishes a fresh content tree.
    pub fn new(
        seed: impl FnOnce(&Path) -> io::Result<()>,
    ) -> Result<Self, Box<dyn Error + Send + Sync>> {
        Self::with_content(seed, |store| store)
    }

    /// Seeds and publishes a fresh tree with a decorator on its real content adapter.
    pub fn with_content(
        seed: impl FnOnce(&Path) -> io::Result<()>,
        wrap: impl FnOnce(Arc<LocalContentStore>) -> Arc<dyn ContentStore>,
    ) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let temp_dir = tempfile::Builder::new()
            .prefix("plainbase-precompute")
            .tempdir()?;
        let root_path = temp_dir.path().join("content");
        let discussion_path = temp_dir.path().join("discussions");
        fs::create_dir(&root_path)?;
        fs::create_dir(&discussion_path)?;
        seed(&root_path)?;

        let root = RootName::require(DiscussionWorld::ROOT)?;
        let content = wrap(Arc::new(
            LocalContentStore::new(root_path.clone())?.with_root_name(root.clone()),
        ));
        let harness = IndexHarness::with_options(
            &root_path,
            IndexHarnessOptions {
                content_store: Some(content.clone()),
                ..IndexHarnessOptions::default()
            },
        )?;
        let setup = || -> Result<_, Box<dyn Error + Send + Sync>> {
            let snapshot = harness.builder.rebuild()?;
            let discussions = Arc::new(LocalDiscussionStore::new(IndexMap::from([(
                root.clone(),
                discussion_path,
            )]))?);
            let db = Arc::new(DiscussionDb::new(&temp_dir.path().join("discussions.db"))?);
            Ok((snapshot, discussions, db))
        };
        let (snapshot, discussions, db) = match setup() {
            Ok(resources) => resources,
            Err(error) => {
                let _ = harness.close();
                return Err(error);
            }
        };
        let rows = Arc::new(SqliteDiscussionRows::new(db.clone()));
        let full_reads = Arc::new(DiscussionFullReads::new(discussions.clone()));
        let sync = Arc::new(DiscussionSyncState::new([root.clone()]));
        let synced = SyncedDiscussionIndex::new(
            rows.clone(),
            discussions.clone(),
            full_reads.clone(),
            sync.clone(),
        );
        Ok(Self {
            root,
            root_path,
            snapshot,
            content,
            discussions,
            rows,
            full_reads,
            sync,
            synced,
            db,
            harness: Some(harness),
            temp_dir: Some(temp_dir),
        })
    }

    /// Borrows the index fixture and its current builder.
    pub fn harness(&self) -> &IndexHarness {
        // Only teardown takes the harness, after this world has been consumed.
        self.harness.as_ref().expect("open precompute world")
    }

    /// Creates a quote marker and derives its row from the file just written.
    pub fn add_quote(
        &self,
        number: u32,
        page: &IndexedPage,
        quote: &str,
        attached_page: Option<PageRef>,
    ) -> Result<DiscussionId, Box<dyn Error + Send + Sync>> {
        let id = DiscussionWorld::discussion_id(number)?;
        let raw = fs::read(self.root_path.join(page.path.value()))?;
        // The capture is persisted in UTF-8 byte offsets. The fixture's JVM inputs are ASCII.
        let start = std::str::from_utf8(&raw)?
            .find(quote)
            .ok_or_else(|| io::Error::other("fixture quote missing from page"))?;
        let capture = QuoteCapture::at(
            &raw,
            start,
            start + quote.len(),
            &[],
            AnchorSelection::Narrowed,
        )?;
        let record = DiscussionRecord::new(DiscussionRecordFields {
            id: id.clone(),
            page: attached_page.unwrap_or_else(|| PageRef {
                page_id: page.id,
                path: page.path.clone(),
            }),
            status: DiscussionStatus::Open,
            created: Date::from_calendar_date(2026, Month::September, 26)?
                .with_hms(10, 0, 0)?
                .assume_utc(),
            started_by: Author {
                actor: Actor {
                    subject: SubjectKey::new("issuer", "precompute-starter")?,
                    label: "Precompute".to_owned(),
                },
                kind: AuthorKind::Human,
            },
            status_change: None,
            anchor: Anchor::Quote(Quote {
                content_hash: CitationFactory.content_hash(&raw),
                commit: None,
                capture,
            }),
            reattachment: None,
            extras: FrontmatterExtras::NONE,
        })?;
        let write = self.discussions.create_files(
            &self.root,
            &id,
            vec![EntryPut {
                name: EntryName::Marker,
                bytes: DiscussionCodec::encode_discussion(&record)?,
            }],
        )?;
        if !matches!(write, StoreWrite::Written(_)) {
            return Err(
                io::Error::other(format!("fixture marker creation failed: {write:?}")).into(),
            );
        }
        self.synced.publish(&self.root, &id, false, &mut || {
            self.discussions.read(&self.root, &id, None)
        })?;
        Ok(id)
    }

    /// Wires precompute with the real adapters, accepting overrides for fault injection.
    pub fn precompute(
        &self,
        alarm: Arc<dyn Alarm>,
        store: Option<Arc<dyn DiscussionStore>>,
        content: Option<Arc<dyn ContentStore>>,
        rows: Option<Arc<dyn DiscussionRows>>,
    ) -> Arc<AnchorPrecompute> {
        let real: Arc<dyn DiscussionStore> = self.discussions.clone();
        let discussions = store.unwrap_or_else(|| real.clone());
        // Share a permit with the other readers only when they use the same store instance.
        let full_reads = if Arc::ptr_eq(&real, &discussions) {
            self.full_reads.clone()
        } else {
            Arc::new(DiscussionFullReads::new(discussions.clone()))
        };
        let content = content.unwrap_or_else(|| self.content.clone());
        let harness = self.harness();
        let builder = harness.builder.clone();
        AnchorPrecompute::new(AnchorPrecomputePorts {
            rows: rows.unwrap_or_else(|| self.rows.clone()),
            discussions,
            contents: Arc::new(move |_| Ok(content.clone())),
            full_reads,
            absence: harness.absence.clone(),
            sync: self.sync.clone(),
            availability: harness.availability.clone(),
            current: Box::new(move || builder.current()),
            alarm,
        })
    }

    /// Closes the databases before removing the test's files.
    pub fn close(mut self) -> Result<(), Box<dyn Error + Send + Sync>> {
        self.teardown()
    }

    fn teardown(&mut self) -> Result<(), Box<dyn Error + Send + Sync>> {
        let Some(temp_dir) = self.temp_dir.take() else {
            return Ok(());
        };
        let discussions = self.db.close();
        let index = self.harness.take().map(IndexHarness::close).transpose();
        let removed = temp_dir.close();
        discussions?;
        index?;
        removed?;
        Ok(())
    }
}

impl Drop for PrecomputeWorld {
    fn drop(&mut self) {
        let _ = self.teardown();
    }
}

/// Supplies the bounded entry read hook on the real local store.
pub type DiscussionEntryReader = Box<dyn Fn(&Path, usize) -> io::Result<Vec<u8>> + Send + Sync>;

/// Observes an entry name before the real store inspects its filesystem type.
pub type DiscussionEntryScan = Box<dyn Fn(&EntryName) -> io::Result<()> + Send + Sync>;

/// Overrides the page bytes and the real store's entry read and scan hooks.
pub struct DiscussionWorldOptions {
    /// The stable revision returned by the fixture's page source.
    pub page_bytes: Vec<u8>,
    /// Optional fault or observation at the entry byte read boundary.
    pub read_entry_bytes: Option<DiscussionEntryReader>,
    /// Optional observation at the recognized entry name boundary.
    pub on_entry_name_scanned: Option<DiscussionEntryScan>,
}

impl Default for DiscussionWorldOptions {
    fn default() -> Self {
        Self {
            page_bytes: b"# Discussion page\n\nA stable page body.\n".to_vec(),
            read_entry_bytes: None,
            on_entry_name_scanned: None,
        }
    }
}

impl fmt::Debug for DiscussionWorldOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscussionWorldOptions")
            .finish_non_exhaustive()
    }
}

/// Selects the store and recovery hooks for a fixture executor.
pub struct DiscussionExecutorOptions {
    /// Optional alternate store for fault injection.
    pub store: Option<Arc<dyn DiscussionStore>>,
    /// Initial delay before recovery retries back off, in milliseconds.
    pub recovery_base_millis: i64,
    /// Runs immediately before recovery attempts to clear the root.
    pub before_clear: ClearHook,
    /// Runs after recovery clears the root.
    pub after_clear: ClearHook,
}

impl Default for DiscussionExecutorOptions {
    fn default() -> Self {
        Self {
            store: None,
            recovery_base_millis: 50,
            before_clear: Box::new(|_| {}),
            after_clear: Box::new(|_| {}),
        }
    }
}

impl fmt::Debug for DiscussionExecutorOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscussionExecutorOptions")
            .field("recovery_base_millis", &self.recovery_base_millis)
            .finish_non_exhaustive()
    }
}

/// A private content tree and real file-backed discussion services for integration tests.
pub struct DiscussionWorld {
    temp_dir: Option<TempDir>,
    base: PathBuf,
    /// The root name shared by the file store, writer, reads and reparser.
    pub root: RootName,
    /// Path to the fixture's content root.
    pub root_path: PathBuf,
    /// Path to the fixture's derived SQLite database.
    pub database_path: PathBuf,
    /// The real database, including the row writer lock and reader pool.
    pub db: Arc<DiscussionDb>,
    /// Unwrapped JDBC-style adapter for inspecting durable state and seeding controls.
    pub rows: Arc<SqliteDiscussionRows>,
    /// Successful row applies made through the fixture services.
    pub row_observer: Arc<DiscussionRowObserver>,
    /// Shared discussion synchronization state.
    pub sync: Arc<DiscussionSyncState>,
    /// Shared root availability with a fixed clock.
    pub availability: Arc<RootAvailability>,
    /// The real disk-backed discussion store.
    pub store: Arc<LocalDiscussionStore>,
    /// The full-read permits shared by services on the same store.
    pub full_reads: Arc<DiscussionFullReads>,
    /// The index used by the real writer to publish derived rows.
    pub index: Arc<SyncedDiscussionIndex>,
    /// The caller-driven alarm shared by fixture executors.
    pub alarm: Arc<ManualAlarm>,
    /// The real discussion read service.
    pub reads: DiscussionReads,
    /// Immutable bytes returned for either fixture page.
    pub page_bytes: Arc<[u8]>,
    /// The guide page used by default for new discussions.
    pub page: PageRef,
    /// The page-level anchor for the guide page.
    pub page_anchor: Anchor,
    /// A distinct reference page for tests that compare page attachments.
    pub other_page: PageRef,
    /// The page-level anchor for the reference page.
    pub other_page_anchor: Anchor,
    /// The human author used by the write helpers.
    pub actor: Author,
    observed_rows: Arc<dyn DiscussionRows>,
    monitor: Arc<ContentWriteMonitor>,
    ids: Arc<WorldIds>,
    clock: Arc<FixedClock>,
}

impl fmt::Debug for DiscussionWorld {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DiscussionWorld")
            .field("root", &self.root)
            .field("root_path", &self.root_path)
            .field("database_path", &self.database_path)
            .finish_non_exhaustive()
    }
}

impl DiscussionWorld {
    /// Name of the fixture's single configured root.
    pub const ROOT: &str = "docs";
    /// Canonical identity of the guide page.
    pub const PAGE_ID: &str = "01900000-0000-4000-8000-000000000001";
    /// Canonical identity of the reference page.
    pub const OTHER_PAGE_ID: &str = "01900000-0000-4000-8000-000000000002";

    /// Opens a fresh fixture using the default page bytes and store hooks.
    pub fn new() -> Result<Self, Box<dyn Error + Send + Sync>> {
        Self::with_options(DiscussionWorldOptions::default())
    }

    /// Opens a fresh fixture with caller-selected overrides to the real store.
    pub fn with_options(
        options: DiscussionWorldOptions,
    ) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let root = RootName::require(Self::ROOT)?;
        let page = PageRef {
            page_id: PageId::require(Self::PAGE_ID)?,
            path: TreePath::require("guide/discussion.md")?,
        };
        let other_page = PageRef {
            page_id: PageId::require(Self::OTHER_PAGE_ID)?,
            path: TreePath::require("reference/other-discussion.md")?,
        };
        let actor = Author {
            actor: Actor {
                subject: SubjectKey::new("discussion-world", "writer")?,
                label: "World writer".to_owned(),
            },
            kind: AuthorKind::Human,
        };
        let clock = Arc::new(FixedClock(
            Date::from_calendar_date(2026, Month::September, 26)?
                .with_hms(10, 0, 0)?
                .assume_utc(),
        ));
        let temp_dir = tempfile::Builder::new()
            .prefix("plainbase-discussion-world")
            .tempdir()?;
        let base = temp_dir.path().to_owned();
        let root_path = base.join(root.value());
        fs::create_dir(&root_path)?;
        let database_path = base.join("data/discussions.db");
        let mut store =
            LocalDiscussionStore::new(IndexMap::from([(root.clone(), root_path.clone())]))?;
        if let Some(read) = options.read_entry_bytes {
            store = store.with_read_entry_bytes(read);
        }
        if let Some(scan) = options.on_entry_name_scanned {
            store = store.with_on_entry_name_scanned(scan);
        }
        let store = Arc::new(store);
        let db = Arc::new(DiscussionDb::new(&database_path)?);
        let rows = Arc::new(SqliteDiscussionRows::new(db.clone()));
        let row_observer = Arc::new(DiscussionRowObserver::default());
        let observed_rows: Arc<dyn DiscussionRows> = Arc::new(ObservedDiscussionRows {
            delegate: rows.clone(),
            observer: row_observer.clone(),
        });
        let sync = Arc::new(DiscussionSyncState::new([root.clone()]));
        let availability = Arc::new(RootAvailability::new(clock.clone()));
        let full_reads = Arc::new(DiscussionFullReads::new(store.clone()));
        let index = Arc::new(SyncedDiscussionIndex::new(
            observed_rows.clone(),
            store.clone(),
            full_reads.clone(),
            sync.clone(),
        ));
        let reads = DiscussionReads::new(
            observed_rows.clone(),
            store.clone(),
            full_reads.clone(),
            sync.clone(),
            availability.clone(),
        );
        let page_anchor = Anchor::Page {
            content_hash: CitationFactory.content_hash(&options.page_bytes),
            commit: None,
        };
        Ok(Self {
            temp_dir: Some(temp_dir),
            base,
            root,
            root_path,
            database_path,
            db,
            rows,
            row_observer,
            sync,
            availability,
            store,
            full_reads,
            index,
            alarm: Arc::new(ManualAlarm::default()),
            reads,
            page_bytes: options.page_bytes.into(),
            other_page_anchor: page_anchor.clone(),
            page_anchor,
            page,
            other_page,
            actor,
            observed_rows,
            monitor: Arc::new(ContentWriteMonitor::default()),
            ids: Arc::new(WorldIds::new()),
            clock,
        })
    }

    /// Borrows the private directory that contains both content and state.
    pub fn base(&self) -> &Path {
        &self.base
    }

    /// Builds the real writer, sharing the fixture's lock, IDs, clock and index.
    pub fn writer(&self, history: Option<Arc<dyn HistoryProvider>>) -> DiscussionWriter {
        let history = history.unwrap_or_else(|| Arc::new(NoOpHistoryProvider));
        let page_bytes = self.page_bytes.clone();
        DiscussionWriter::new(DiscussionWriterPorts {
            monitor: self.monitor.clone(),
            store: self.store.clone(),
            pages: Arc::new(move |_: &RootName, _: &PageRef| {
                Ok(ContentRead::Bytes(page_bytes.to_vec()))
            }),
            histories: Arc::new(move |_| history.clone()),
            index: self.index.clone(),
            ids: self.ids.clone(),
            clock: self.clock.clone(),
        })
    }

    /// Starts a discussion on the guide page with the default body when none is supplied.
    pub fn start_discussion(
        &self,
        grant: &DiscussionGrant,
        body: Option<&str>,
        history: Option<Arc<dyn HistoryProvider>>,
    ) -> Result<DiscussionId, DiscussionWorldWriteError> {
        self.start_discussion_on(
            grant,
            &self.page,
            &self.page_anchor,
            body.unwrap_or("First comment from the real writer.\n"),
            history,
        )
    }

    /// Starts a discussion on the supplied page with a page-level anchor.
    pub fn start_discussion_on(
        &self,
        grant: &DiscussionGrant,
        page: &PageRef,
        anchor: &Anchor,
        body: &str,
        history: Option<Arc<dyn HistoryProvider>>,
    ) -> Result<DiscussionId, DiscussionWorldWriteError> {
        if !matches!(anchor, Anchor::Page { .. }) {
            return Err(DiscussionWorldWriteError::ExpectedPageAnchor);
        }
        let command = DiscussionCommand::Start(Start {
            root: self.root.clone(),
            actor: self.actor.clone(),
            page: page.clone(),
            anchor: anchor.clone(),
            body: body.to_owned(),
        });
        match self.write(grant, command, history)? {
            DiscussionWriteOutcome::Done { id, .. } => Ok(id),
            DiscussionWriteOutcome::Refused(refusal) => {
                Err(DiscussionWorldWriteError::StartRefused(refusal))
            }
        }
    }

    /// Adds a comment with the fixture's author and returns the writer's outcome.
    pub fn add_comment(
        &self,
        grant: &DiscussionGrant,
        id: &DiscussionId,
        body: &str,
        history: Option<Arc<dyn HistoryProvider>>,
    ) -> Result<DiscussionWriteOutcome, DiscussionWorldWriteError> {
        self.write(
            grant,
            DiscussionCommand::AddComment(AddComment {
                root: self.root.clone(),
                actor: self.actor.clone(),
                id: id.clone(),
                body: body.to_owned(),
            }),
            history,
        )
    }

    fn write(
        &self,
        grant: &DiscussionGrant,
        command: DiscussionCommand,
        history: Option<Arc<dyn HistoryProvider>>,
    ) -> Result<DiscussionWriteOutcome, DiscussionWorldWriteError> {
        if grant.root() != Some(command.root()) || grant.action() != command.action() {
            return Err(DiscussionWorldWriteError::GrantMismatch);
        }
        self.writer(history)
            .write(grant, command)
            .map_err(DiscussionWorldWriteError::Write)
    }

    /// Borrows the observed adapter for tests that need to control the row writer directly.
    pub fn observed_rows(&self) -> &Arc<dyn DiscussionRows> {
        &self.observed_rows
    }

    /// Builds the real reparser, with a separate permit for a different store instance.
    pub fn reparser(&self, store: Option<Arc<dyn DiscussionStore>>) -> DiscussionReparser {
        let real: Arc<dyn DiscussionStore> = self.store.clone();
        let store = store.unwrap_or_else(|| real.clone());
        // Reuse the limiter only when both services read through the same store instance.
        let full_reads = if Arc::ptr_eq(&real, &store) {
            self.full_reads.clone()
        } else {
            Arc::new(DiscussionFullReads::new(store.clone()))
        };
        DiscussionReparser::new(
            IndexSet::from([self.root.clone()]),
            self.observed_rows.clone(),
            store,
            full_reads,
        )
    }

    /// Submits a changed on-disk discussion directly to the reparser.
    pub fn reparse_changed(&self, id: &DiscussionId) -> Result<ReparseOutcome, ServiceError> {
        self.reparser(None).reparse_one(&self.root, id)
    }

    /// Builds an executor with 50 ms checks. Call its start method to attach recovery.
    pub fn executor(&self, options: DiscussionExecutorOptions) -> Arc<DiscussionReparseExecutor> {
        let mut ports = DiscussionReparseExecutorPorts::new(
            Arc::new(self.reparser(options.store)),
            self.sync.clone(),
            self.availability.clone(),
            self.alarm.clone(),
        );
        ports.check_delay_millis = 50;
        ports.recovery_base_millis = options.recovery_base_millis;
        ports.before_clear = options.before_clear;
        ports.after_clear = options.after_clear;
        let alarm = self.alarm.clone();
        ports.nano_time = Box::new(move || alarm.now_nanos.load(Ordering::Relaxed));
        DiscussionReparseExecutor::new(ports)
    }

    /// Shuts down the manual alarm, closes the database, then removes the private tree.
    pub fn close(mut self) -> Result<(), Box<dyn Error + Send + Sync>> {
        self.teardown()
    }

    fn teardown(&mut self) -> Result<(), Box<dyn Error + Send + Sync>> {
        let Some(temp_dir) = self.temp_dir.take() else {
            return Ok(());
        };
        self.alarm.shutdown();
        let closed = self.db.close();
        let removed = temp_dir.close();
        closed?;
        removed?;
        Ok(())
    }

    /// Decodes the canonical fixture discussion ID for a sequence number.
    pub fn discussion_id(number: u32) -> Result<DiscussionId, DiscussionIdError> {
        DiscussionId::require(&canonical_id_value(number))
    }

    /// Decodes the canonical fixture comment ID for a sequence number.
    pub fn comment_id(number: u32) -> Result<CommentId, CommentIdError> {
        CommentId::require(&canonical_id_value(number))
    }
}

impl Drop for DiscussionWorld {
    fn drop(&mut self) {
        let _ = self.teardown();
    }
}

/// A refusal to drive the real writer through the fixture.
#[derive(Debug)]
pub enum DiscussionWorldWriteError {
    /// The grant names a different root or action.
    GrantMismatch,
    /// The start helper requires a page-level anchor.
    ExpectedPageAnchor,
    /// The real writer refused the start command.
    StartRefused(DiscussionRefusal),
    /// The real writer returned a capability error.
    Write(ServiceError),
}

impl fmt::Display for DiscussionWorldWriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GrantMismatch => f.write_str("discussion grant does not match command"),
            Self::ExpectedPageAnchor => {
                f.write_str("discussion start requires a page-level anchor")
            }
            Self::StartRefused(refusal) => {
                write!(f, "discussion start did not complete: {refusal:?}")
            }
            Self::Write(error) => error.fmt(f),
        }
    }
}

impl Error for DiscussionWorldWriteError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Write(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Debug)]
struct FixedClock(OffsetDateTime);

impl Clock for FixedClock {
    fn now(&self) -> OffsetDateTime {
        self.0
    }
}

#[derive(Debug)]
struct WorldIds {
    discussions: AtomicU32,
    comments: AtomicU32,
}

impl WorldIds {
    fn new() -> Self {
        Self {
            discussions: AtomicU32::new(1),
            comments: AtomicU32::new(101),
        }
    }
}

impl DiscussionIdProvider for WorldIds {
    fn next_discussion(&self) -> DiscussionId {
        let number = self.discussions.fetch_add(1, Ordering::Relaxed);
        // The infallible provider uses unsigned wrapping counters so the fixed UUIDv7 prefix
        // and any eight hex digits always form a valid UUID, even after the signed range.
        DiscussionId::require(&canonical_id_value(number)).expect("fixed UUIDv7 format")
    }

    fn next_comment(&self) -> CommentId {
        let number = self.comments.fetch_add(1, Ordering::Relaxed);
        // The fixed UUIDv7 prefix and a zero-padded unsigned suffix are always canonical.
        CommentId::require(&canonical_id_value(number)).expect("fixed UUIDv7 format")
    }
}

fn canonical_id_value(number: u32) -> String {
    format!("01900000-0000-7000-8000-{number:012x}")
}

/// A successfully applied row update, with its original stamp and match invalidation flag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedRowApply {
    /// The root written by the adapter.
    pub root: RootName,
    /// The discussion written by the adapter.
    pub id: DiscussionId,
    /// The update passed to the adapter.
    pub update: RowUpdate,
    /// The caller-supplied stamp, including any racy flag.
    pub stamp: Option<Stamp>,
    /// Whether the update invalidates the cached match.
    pub drop_match: bool,
}

/// A snapshot-capable recorder for the observed row adapter.
#[derive(Debug, Default)]
pub struct DiscussionRowObserver {
    events: Mutex<Vec<ObservedRowApply>>,
}

impl DiscussionRowObserver {
    /// Returns a snapshot in apply order.
    pub fn applies(&self) -> Vec<ObservedRowApply> {
        lock(&self.events).clone()
    }

    /// Clears the recorded history.
    pub fn clear(&self) {
        lock(&self.events).clear();
    }

    /// Appends a completed apply to the recorder.
    pub fn applied(
        &self,
        root: &RootName,
        id: &DiscussionId,
        update: &RowUpdate,
        stamp: Option<&Stamp>,
        drop_match: bool,
    ) {
        lock(&self.events).push(ObservedRowApply {
            root: root.clone(),
            id: id.clone(),
            update: update.clone(),
            stamp: stamp.cloned(),
            drop_match,
        });
    }
}

struct ObservedDiscussionRows {
    delegate: Arc<SqliteDiscussionRows>,
    observer: Arc<DiscussionRowObserver>,
}

impl DiscussionRows for ObservedDiscussionRows {
    fn write(&self, body: RowWriterBody<'_>) -> Result<(), DiscussionPersistenceFailure> {
        self.delegate.write(Box::new(|delegate| {
            body(&mut ObservedRowWriter {
                delegate,
                observer: &self.observer,
            });
        }))
    }

    fn try_write(&self, body: RowWriterBody<'_>) -> Result<bool, DiscussionPersistenceFailure> {
        self.delegate.try_write(Box::new(|delegate| {
            body(&mut ObservedRowWriter {
                delegate,
                observer: &self.observer,
            });
        }))
    }

    fn page_count(
        &self,
        root: &RootName,
        page_id: PageId,
    ) -> Result<i32, DiscussionPersistenceFailure> {
        self.delegate.page_count(root, page_id)
    }

    fn row(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<Option<DiscussionRow>, RowReadError> {
        self.delegate.row(root, id)
    }

    fn entry(
        &self,
        root: &RootName,
        id: &DiscussionId,
        name: &EntryName,
    ) -> Result<Option<EntryRow>, RowReadError> {
        self.delegate.entry(root, id, name)
    }

    fn on_page_raw(
        &self,
        root: &RootName,
        page_id: PageId,
        path: &TreePath,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<Vec<DiscussionRow>, RowReadError> {
        self.delegate.on_page_raw(root, page_id, path, after, limit)
    }

    fn ids(
        &self,
        root: &RootName,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<Vec<DiscussionId>, RowReadError> {
        self.delegate.ids(root, after, limit)
    }

    fn rows_after(
        &self,
        root: &RootName,
        after: Option<&DiscussionId>,
        limit: i32,
    ) -> Result<Vec<DiscussionRow>, RowReadError> {
        self.delegate.rows_after(root, after, limit)
    }

    fn cached(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<Option<CachedMatch>, DiscussionPersistenceFailure> {
        self.delegate.cached(root, id)
    }
}

struct ObservedRowWriter<'a> {
    delegate: &'a mut dyn DiscussionRowWriter,
    observer: &'a DiscussionRowObserver,
}

impl DiscussionRowWriter for ObservedRowWriter<'_> {
    fn truncate(&mut self) -> Result<(), DiscussionPersistenceFailure> {
        self.delegate.truncate()
    }

    fn apply(
        &mut self,
        root: &RootName,
        id: &DiscussionId,
        update: ApplicableUpdate<'_>,
        stamp: Option<&Stamp>,
        drop_match: bool,
    ) -> Result<(), DiscussionPersistenceFailure> {
        let observation = update.as_update();
        // Keep the event stream in database write order and record only writes the adapter accepted.
        self.delegate.apply(root, id, update, stamp, drop_match)?;
        self.observer
            .applied(root, id, observation, stamp, drop_match);
        Ok(())
    }

    fn store_match(
        &mut self,
        root: &RootName,
        id: &DiscussionId,
        anchor_hash: &str,
        page_hash: &str,
        matched: &AnchorMatch,
    ) -> Result<(), DiscussionPersistenceFailure> {
        self.delegate
            .store_match(root, id, anchor_hash, page_hash, matched)
    }
}

/// A synchronous alarm driven by the test, with logical time for the executor's delayed checks.
#[derive(Default)]
pub struct ManualAlarm {
    state: Mutex<AlarmState>,
    now_nanos: AtomicI64,
}

impl fmt::Debug for ManualAlarm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ManualAlarm").finish_non_exhaustive()
    }
}

#[derive(Default)]
struct AlarmState {
    scheduled: Vec<Scheduled>,
    recorded_delays: Vec<i64>,
    closed: bool,
}

struct Scheduled {
    delay_millis: i64,
    due_nanos: i64,
    action: AlarmAction,
}

/// No task matched the manual alarm's requested delay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoScheduledAlarm(Option<i64>);

impl fmt::Display for NoScheduledAlarm {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0 {
            Some(delay) => write!(f, "no scheduled task for delay {delay}"),
            None => f.write_str("no scheduled task for delay null"),
        }
    }
}

impl Error for NoScheduledAlarm {}

impl Alarm for ManualAlarm {
    fn after(
        &self,
        delay_millis: i64,
        action: AlarmAction,
    ) -> Result<(), Box<dyn Error + Send + Sync>> {
        let mut state = lock(&self.state);
        if state.closed {
            return Err(io::Error::other("manual alarm is closed").into());
        }
        let due_nanos = self
            .now_nanos
            .load(Ordering::Relaxed)
            .saturating_add(delay_millis.max(0).saturating_mul(1_000_000));
        state.scheduled.push(Scheduled {
            delay_millis,
            due_nanos,
            action,
        });
        state.recorded_delays.push(delay_millis);
        Ok(())
    }
}

impl ManualAlarm {
    /// Returns every armed delay in arm order, including tasks that already ran.
    pub fn delays(&self) -> Vec<i64> {
        lock(&self.state).recorded_delays.clone()
    }

    /// Counts queued actions with a zero delay.
    pub fn pending_immediate_count(&self) -> usize {
        lock(&self.state)
            .scheduled
            .iter()
            .filter(|task| task.delay_millis == 0)
            .count()
    }

    /// Runs the first action matching the delay, or the oldest action when no delay is specified.
    pub fn run_next(&self, delay_millis: Option<i64>) -> Result<(), NoScheduledAlarm> {
        let action = self
            .take_next(delay_millis)
            .ok_or(NoScheduledAlarm(delay_millis))?;
        action();
        Ok(())
    }

    /// Runs matching actions in arm order until there are none left, including new matching actions.
    pub fn run_all(&self, delay_millis: Option<i64>) {
        while let Some(action) = self.take_next(delay_millis) {
            action();
        }
    }

    fn take_next(&self, delay_millis: Option<i64>) -> Option<AlarmAction> {
        let mut state = lock(&self.state);
        let position = state
            .scheduled
            .iter()
            .position(|task| delay_millis.is_none_or(|delay| task.delay_millis == delay))?;
        let task = state.scheduled.remove(position);
        // Move time forward without sleeping. Run the callback after releasing the lock so it can rearm.
        self.now_nanos.fetch_max(task.due_nanos, Ordering::Relaxed);
        Some(task.action)
    }

    fn shutdown(&self) {
        let pending = {
            let mut state = lock(&self.state);
            state.closed = true;
            std::mem::take(&mut state.scheduled)
        };
        drop(pending);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
