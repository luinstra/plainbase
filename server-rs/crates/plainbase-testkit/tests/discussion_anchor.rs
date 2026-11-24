//! Port of the real-adapter cases in DiscussionAnchorMatchesTest and DiscussionPageResolverTest.

use std::collections::HashSet;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use indexmap::IndexSet;
use plainbase_domain::content::{ContentRead, TreePath};
use plainbase_domain::discussion::{
    Actor, Anchor, AnchorMatch, AnchorSelection, Author, AuthorKind, CachedMatch, CommentId,
    DiscussionCodec, DiscussionId, DiscussionIndex, DiscussionPersistenceFailure, DiscussionRecord,
    DiscussionRecordFields, DiscussionRow, DiscussionRows, DiscussionStatus, EntriesRead,
    EntryName, EntryPath, EntryPut, EntryRow, EntryVersion, FrontmatterExtras, MatchRange,
    PageBytes, PageRef, Quote, QuoteCapture, RowReadError, RowWriterBody, StoreWrite,
};
use plainbase_domain::kt::Clock;
use plainbase_domain::page::{PageId, PageIndex};
use plainbase_domain::principal::{SubjectKey, discussion_grant_for_tests};
use plainbase_domain::repository::{IdMapRepository, RetirementRepository, Supersession};
use plainbase_domain::root::{
    AbsenceProof, AcceptedSource, BindingRef, RootName, RootedPageId, RootedPath,
};
use plainbase_domain::service::{
    AbsenceClassifier, AddComment, AnchorMatches, CitationFactory, ContentWriteMonitor,
    DiscussionAnchorMatch, DiscussionCommand, DiscussionIdProvider, DiscussionPageResolution,
    DiscussionPageResolver, DiscussionSyncState, DiscussionWriteOutcome, DiscussionWriter,
    DiscussionWriterPorts, Reattach, ReliedOn,
};
use plainbase_git::NoOpHistoryProvider;
use plainbase_store::discussion::JdbcDiscussionRows;
use plainbase_testkit::{
    AbsenceWorld, DiscussionWorld, DiscussionWorldOptions, allow_all_policies,
};
use rusqlite::Connection;
use time::{Date, Month, OffsetDateTime};

const RAW: &str = "A quote in the page";
const EXACT: AnchorMatch = AnchorMatch::Exact {
    range: MatchRange {
        byte_start: 2,
        byte_end: 7,
    },
};

fn author() -> Author {
    Author {
        actor: Actor {
            subject: SubjectKey::new("issuer", "starter").unwrap(),
            label: "Starter".to_owned(),
        },
        kind: AuthorKind::Human,
    }
}

fn anchor_world(number: u32) -> (DiscussionWorld, DiscussionRecord) {
    let world = DiscussionWorld::with_options(DiscussionWorldOptions {
        page_bytes: RAW.as_bytes().to_vec(),
        ..DiscussionWorldOptions::default()
    })
    .unwrap();
    let id = DiscussionWorld::discussion_id(number).unwrap();
    let record = DiscussionRecord::new(DiscussionRecordFields {
        id: id.clone(),
        page: PageRef {
            page_id: world.page.page_id,
            path: TreePath::require("guide.md").unwrap(),
        },
        status: DiscussionStatus::Open,
        created: AnchorWriteInputs.now(),
        started_by: author(),
        status_change: None,
        anchor: Anchor::Quote(Quote {
            content_hash: CitationFactory.content_hash(RAW.as_bytes()),
            commit: None,
            // The fixture is ASCII, so the JVM's string indices are also UTF-8 byte offsets.
            capture: QuoteCapture::at(RAW.as_bytes(), 2, 7, &[], AnchorSelection::Narrowed)
                .unwrap(),
        }),
        reattachment: None,
        extras: FrontmatterExtras::NONE,
    })
    .unwrap();
    assert!(matches!(
        world
            .store
            .create_files(
                &world.root,
                &id,
                vec![EntryPut {
                    name: EntryName::Marker,
                    bytes: DiscussionCodec::encode_discussion(&record).unwrap(),
                }],
            )
            .unwrap(),
        StoreWrite::Written(_)
    ));
    world
        .index
        .publish(&world.root, &id, false, &mut || {
            world.store.read(&world.root, &id, None)
        })
        .unwrap();
    (world, record)
}

fn row(world: &DiscussionWorld, record: &DiscussionRecord) -> DiscussionRow {
    world
        .rows
        .row(&world.root, &record.fields().id)
        .unwrap()
        .unwrap()
}

fn matcher(world: &DiscussionWorld, rows: Arc<dyn DiscussionRows>) -> AnchorMatches {
    AnchorMatches::new(
        rows,
        world.store.clone(),
        world.full_reads.clone(),
        world.sync.clone(),
    )
}

fn page_bytes(raw: &str) -> PageBytes {
    PageBytes::of(raw.as_bytes().to_vec(), Vec::new())
}

fn match_one(
    world: &DiscussionWorld,
    matcher: &AnchorMatches,
    hash: &str,
    row: &DiscussionRow,
    load: impl FnOnce() -> PageBytes,
) -> DiscussionAnchorMatch {
    let result = matcher
        .for_page(
            &world.root,
            world.page.page_id,
            hash,
            std::slice::from_ref(row),
            || Ok(load()),
        )
        .unwrap();
    let [matched] = result.try_into().expect("expected one anchor match");
    matched
}

struct AnchorWriteInputs;

impl Clock for AnchorWriteInputs {
    fn now(&self) -> OffsetDateTime {
        Date::from_calendar_date(2026, Month::September, 26)
            .unwrap()
            .with_hms(10, 0, 0)
            .unwrap()
            .assume_utc()
    }
}

impl DiscussionIdProvider for AnchorWriteInputs {
    fn next_discussion(&self) -> DiscussionId {
        panic!("this test only writes to an existing discussion")
    }

    fn next_comment(&self) -> CommentId {
        DiscussionWorld::comment_id(0x101).unwrap()
    }
}

fn writer(world: &DiscussionWorld) -> DiscussionWriter {
    let bytes = world.page_bytes.clone();
    DiscussionWriter::new(DiscussionWriterPorts {
        monitor: Arc::new(ContentWriteMonitor::default()),
        store: world.store.clone(),
        pages: Arc::new(move |_: &RootName, _: &PageRef| Ok(ContentRead::Bytes(bytes.to_vec()))),
        histories: Arc::new(|_| Arc::new(NoOpHistoryProvider)),
        index: world.index.clone(),
        ids: Arc::new(AnchorWriteInputs),
        clock: Arc::new(AnchorWriteInputs),
    })
}

#[test]
fn a_computed_match_carries_actual_bytes_hash_rather_than_the_stale_index_hash() {
    let (world, record) = anchor_world(1);
    let row = row(&world, &record);
    let current = page_bytes("Added before. A quote in the page");
    let current_hash = current.hash().to_owned();
    let indexed_hash = CitationFactory.content_hash(RAW.as_bytes());
    let matches = matcher(&world, world.rows.clone());

    let result = match_one(&world, &matches, &indexed_hash, &row, || current);
    assert!(matches!(result.r#match, AnchorMatch::Moved { .. }));
    assert_eq!(result.page_hash.as_deref(), Some(current_hash.as_str()));
    assert_ne!(result.page_hash.as_deref(), Some(indexed_hash.as_str()));

    let cached = match_one(&world, &matches, &current_hash, &row, || {
        panic!("cached current result must not reread the page")
    });
    assert_eq!(cached.page_hash.as_deref(), Some(current_hash.as_str()));
    assert_eq!(cached.r#match, result.r#match);
    world.close().unwrap();
}

#[test]
fn a_cache_hit_reuses_its_match_without_reading_page_bytes() {
    let (world, record) = anchor_world(1);
    let row = row(&world, &record);
    let hash = CitationFactory.content_hash(RAW.as_bytes());
    let rows: &dyn DiscussionRows = world.rows.as_ref();
    rows.writing(|writer| {
        writer.store_match(
            &world.root,
            &row.id,
            row.anchor_hash.as_deref().unwrap(),
            &hash,
            &EXACT,
        )
    })
    .unwrap();
    let matches = matcher(&world, world.rows.clone());

    let result = match_one(&world, &matches, &hash, &row, || {
        panic!("a cache hit must not read page bytes")
    });
    assert_eq!(result.r#match, EXACT);
    assert_eq!(result.page_hash.as_deref(), Some(hash.as_str()));
    assert_eq!(matches.page_reads(), 0);
    assert_eq!(matches.hits(), 1);
    assert_eq!(matches.computations(), 0);
    world.close().unwrap();
}

#[test]
fn a_cache_read_failure_enters_unsynced_and_still_serves_the_file_backed_match() {
    let (world, record) = anchor_world(12);
    let row = row(&world, &record);
    let hash = CitationFactory.content_hash(RAW.as_bytes());
    let connection = Connection::open(&world.database_path).unwrap();
    connection
        .execute_batch("ALTER TABLE anchor_match RENAME TO anchor_match_faulted")
        .unwrap();
    let matches = matcher(&world, world.rows.clone());

    let result = match_one(&world, &matches, &hash, &row, || {
        // The missing table can also fail a cache write. Check the read failure before that write.
        assert!(world.sync.is_unsynced(&world.root).unwrap());
        page_bytes(RAW)
    });

    connection
        .execute_batch("ALTER TABLE anchor_match_faulted RENAME TO anchor_match")
        .unwrap();
    connection.close().unwrap();
    assert_eq!(result.r#match, EXACT);
    assert!(world.sync.is_unsynced(&world.root).unwrap());
    world.close().unwrap();
}

#[test]
fn an_already_unsynced_root_skips_anchor_cache_reads() {
    let (world, record) = anchor_world(13);
    let row = row(&world, &record);
    let hash = CitationFactory.content_hash(RAW.as_bytes());
    let rows = Arc::new(FaultingRows::new(&world, RowFault::CacheRead));
    let matches = matcher(&world, rows.clone());
    world.sync.enter(&world.root, "fixture unsynced").unwrap();

    let result = match_one(&world, &matches, &hash, &row, || page_bytes(RAW));
    assert_eq!(result.r#match, EXACT);
    assert_eq!(rows.cache_reads.load(Ordering::Relaxed), 0);
    world.close().unwrap();
}

#[test]
fn a_new_comment_keeps_the_cached_match() {
    let (world, record) = anchor_world(10);
    let initial = row(&world, &record);
    let id = initial.id.clone();
    let hash = CitationFactory.content_hash(RAW.as_bytes());
    let matches = matcher(&world, world.rows.clone());
    match_one(&world, &matches, &hash, &initial, || page_bytes(RAW));

    let command = DiscussionCommand::AddComment(AddComment {
        root: world.root.clone(),
        actor: author(),
        id: id.clone(),
        body: "second comment".to_owned(),
    });
    let grant =
        discussion_grant_for_tests(world.root.clone(), command.action(), ReliedOn::default());
    assert!(matches!(
        writer(&world).write(&grant, command).unwrap(),
        DiscussionWriteOutcome::Done { .. }
    ));
    let updated = row(&world, &record);
    let cached = world.rows.cached(&world.root, &id).unwrap().unwrap();
    assert_eq!(updated.comment_count, 1);
    assert_eq!(
        Some(cached.anchor_hash.as_str()),
        updated.anchor_hash.as_deref()
    );
    assert_eq!(cached.page_hash, hash);
    let result = match_one(&world, &matches, &hash, &updated, || page_bytes(RAW));
    assert_eq!(result.r#match, EXACT);
    assert_eq!(matches.hits(), 1);
    assert_eq!(matches.computations(), 1);
    world.close().unwrap();
}

#[test]
fn a_reattach_on_an_unchanged_page_recomputes() {
    let (world, record) = anchor_world(11);
    let initial = row(&world, &record);
    let id = initial.id.clone();
    let hash = CitationFactory.content_hash(RAW.as_bytes());
    let matches = matcher(&world, world.rows.clone());
    match_one(&world, &matches, &hash, &initial, || page_bytes(RAW));
    let prior = world.rows.cached(&world.root, &id).unwrap().unwrap();
    let Anchor::Quote(quote) = &record.fields().anchor else {
        panic!("expected a quote marker")
    };

    let command = DiscussionCommand::Reattach(Reattach {
        root: world.root.clone(),
        actor: author(),
        id: id.clone(),
        anchor: quote.clone(),
    });
    let grant =
        discussion_grant_for_tests(world.root.clone(), command.action(), ReliedOn::default());
    assert!(matches!(
        writer(&world).write(&grant, command).unwrap(),
        DiscussionWriteOutcome::Done { .. }
    ));
    let updated = row(&world, &record);
    let updated_hash = updated.anchor_hash.clone();
    assert_ne!(updated_hash.as_deref(), Some(prior.anchor_hash.as_str()));
    assert!(world.rows.cached(&world.root, &id).unwrap().is_none());
    let rows: &dyn DiscussionRows = world.rows.as_ref();
    rows.writing(|writer| {
        writer.store_match(&world.root, &id, &prior.anchor_hash, &hash, &prior.r#match)
    })
    .unwrap();

    match_one(&world, &matches, &hash, &updated, || page_bytes(RAW));

    assert_eq!(matches.computations(), 2);
    let cached = world.rows.cached(&world.root, &id).unwrap().unwrap();
    assert_eq!(Some(cached.anchor_hash), updated_hash);
    assert_eq!(cached.page_hash, hash);
    world.close().unwrap();
}

#[test]
fn a_page_edit_invalidates() {
    let (world, record) = anchor_world(12);
    let row = row(&world, &record);
    let hash = CitationFactory.content_hash(RAW.as_bytes());
    let matches = matcher(&world, world.rows.clone());
    match_one(&world, &matches, &hash, &row, || page_bytes(RAW));
    let edited = "A revised quote in the page";
    let edited_hash = CitationFactory.content_hash(edited.as_bytes());
    let id = row.id.clone();

    let result = match_one(&world, &matches, &edited_hash, &row, || page_bytes(edited));
    assert_eq!(
        result.r#match,
        AnchorMatch::Moved {
            range: MatchRange {
                byte_start: 10,
                byte_end: 15
            }
        }
    );
    assert_eq!(matches.computations(), 2);
    assert_eq!(
        world
            .rows
            .cached(&world.root, &id)
            .unwrap()
            .unwrap()
            .page_hash,
        edited_hash
    );
    world.close().unwrap();
}

fn marker_version(world: &DiscussionWorld, id: &DiscussionId) -> EntryVersion {
    let EntriesRead::Present { entries, .. } = world.store.read(&world.root, id, None).unwrap()
    else {
        panic!("expected a present discussion");
    };
    let mut markers = entries
        .into_iter()
        .filter(|entry| entry.name == EntryName::Marker);
    let marker = markers.next().expect("expected a marker");
    assert!(markers.next().is_none());
    marker.version
}

#[test]
fn a_cache_miss_matches_once_and_stores_the_marker_hash() {
    let (world, record) = anchor_world(2);
    let row = row(&world, &record);
    let hash = CitationFactory.content_hash(RAW.as_bytes());
    let id = row.id.clone();
    let old_version = marker_version(&world, &id);
    let changed = DiscussionRecord::new(DiscussionRecordFields {
        extras: FrontmatterExtras::from_parts(None, &["note: changed"]),
        ..record.fields().clone()
    })
    .unwrap();
    let bytes = DiscussionCodec::encode_discussion(&changed).unwrap();
    assert!(matches!(
        world
            .store
            .replace(
                &world.root,
                &EntryPath {
                    id: id.clone(),
                    name: EntryName::Marker
                },
                &old_version,
                &bytes,
            )
            .unwrap(),
        StoreWrite::Written(_)
    ));
    let changed_version = marker_version(&world, &id);
    let matches = matcher(&world, world.rows.clone());
    let mut page_reads = 0;

    let result = match_one(&world, &matches, &hash, &row, || {
        page_reads += 1;
        page_bytes(RAW)
    });
    assert_eq!(result.r#match, EXACT);
    assert_eq!(page_reads, 1);
    assert_eq!(matches.computations(), 1);
    let cached = world.rows.cached(&world.root, &id).unwrap().unwrap();
    assert_eq!(cached.anchor_hash, changed_version.token);
    assert_ne!(
        Some(cached.anchor_hash.as_str()),
        row.anchor_hash.as_deref()
    );
    assert_eq!(cached.page_hash, hash);
    world.close().unwrap();
}

#[test]
fn a_cache_store_failure_still_serves_the_computed_match() {
    let (world, record) = anchor_world(3);
    let row = row(&world, &record);
    let hash = CitationFactory.content_hash(RAW.as_bytes());
    let matches = matcher(
        &world,
        Arc::new(FaultingRows::new(&world, RowFault::CacheWrite)),
    );
    let warnings = Warnings::default();
    // A second registered subscriber: with only one, tracing caches a callsite as off when another test thread reaches it first.
    let _peer = tracing::Dispatch::new(tracing::subscriber::NoSubscriber::new());

    let result = tracing::subscriber::with_default(warnings.clone(), || {
        match_one(&world, &matches, &hash, &row, || page_bytes(RAW))
    });
    assert_eq!(result.r#match, EXACT);
    assert!(world.sync.is_unsynced(&world.root).unwrap());
    assert!(
        warnings
            .0
            .lock()
            .unwrap()
            .iter()
            .any(|message| message.contains("discussion match cache write failed"))
    );
    world.close().unwrap();
}

#[test]
fn an_id_map_only_rename_is_unavailable_while_its_old_binding_is_in_limbo() {
    let main = tempfile::tempdir().unwrap();
    let extra_dir = tempfile::tempdir().unwrap();
    let world = AbsenceWorld::new(main.path(), extra_dir.path()).unwrap();
    let root = RootName::require("docs").unwrap();
    let extra = RootName::require("extra").unwrap();
    let id = PageId::require("01900000-0000-4000-8000-000000000005").unwrap();
    let old_path = TreePath::require("guide/old.md").unwrap();
    world
        .id_map
        .bind(
            &RootedPath {
                root: root.clone(),
                path: old_path.clone(),
            },
            id,
            true,
            &Supersession::none(),
        )
        .unwrap();
    let resolver = DiscussionPageResolver::new(
        Arc::new(DiscussionSyncState::new([root.clone(), extra.clone()])),
        world.availability.clone(),
        Arc::new(AbsenceClassifier::new(
            world.id_map.clone(),
            allow_all_policies([root.clone(), extra]),
        )),
    );
    let snapshot = PageIndex::new(Vec::new()).unwrap();

    assert_eq!(
        resolver.resolve(&root, id, None, &snapshot).unwrap(),
        DiscussionPageResolution::Unavailable
    );
    assert_eq!(
        resolver
            .resolve(&root, id, Some(&old_path), &snapshot)
            .unwrap(),
        DiscussionPageResolution::Unavailable
    );

    let proof = AbsenceProof::accepted(
        root.clone(),
        AcceptedSource::Operator,
        world.retirements.observation(&root).unwrap(),
        world.retirements.binding_epoch(&root).unwrap(),
        IndexSet::from([BindingRef { path: old_path, id }]),
    )
    .unwrap();
    assert_eq!(
        world
            .retirements
            .apply_proofs(&[proof], &HashSet::new(), &HashSet::new, &[])
            .unwrap(),
        IndexSet::from([RootedPageId {
            root: root.clone(),
            id
        }]),
    );
    assert_eq!(
        resolver.resolve(&root, id, None, &snapshot).unwrap(),
        DiscussionPageResolution::Orphaned
    );
    world.close().unwrap();
}

#[derive(Debug, Clone, Copy)]
enum RowFault {
    CacheRead,
    CacheWrite,
}

struct FaultingRows {
    delegate: Arc<JdbcDiscussionRows>,
    fault: RowFault,
    cache_reads: AtomicUsize,
}

impl FaultingRows {
    fn new(world: &DiscussionWorld, fault: RowFault) -> Self {
        Self {
            delegate: world.rows.clone(),
            fault,
            cache_reads: AtomicUsize::new(0),
        }
    }
}

impl DiscussionRows for FaultingRows {
    fn write(&self, body: RowWriterBody<'_>) -> Result<(), DiscussionPersistenceFailure> {
        self.delegate.write(body)
    }

    fn try_write(&self, body: RowWriterBody<'_>) -> Result<bool, DiscussionPersistenceFailure> {
        match self.fault {
            RowFault::CacheRead => self.delegate.try_write(body),
            RowFault::CacheWrite => Err(DiscussionPersistenceFailure::new(io::Error::other(
                "cache write failed",
            ))),
        }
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
        if matches!(self.fault, RowFault::CacheRead) {
            self.cache_reads.fetch_add(1, Ordering::Relaxed);
            panic!("unsynced roots must not read the anchor cache");
        }
        self.delegate.cached(root, id)
    }
}

#[derive(Clone, Default)]
struct Warnings(Arc<std::sync::Mutex<Vec<String>>>);

impl tracing::Subscriber for Warnings {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        *metadata.level() == tracing::Level::WARN
    }

    // Parallel tests can reach the same callsite with a different subscriber.
    fn register_callsite(
        &self,
        _: &'static tracing::Metadata<'static>,
    ) -> tracing::subscriber::Interest {
        tracing::subscriber::Interest::sometimes()
    }

    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        struct Message(Option<String>);
        impl tracing::field::Visit for Message {
            fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                if field.name() == "message" {
                    self.0 = Some(format!("{value:?}"));
                }
            }
        }

        let mut message = Message(None);
        event.record(&mut message);
        if let Some(message) = message.0 {
            self.0.lock().unwrap().push(message);
        }
    }
}
