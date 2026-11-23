//! Ports eight Kotlin suites: `IndexBuilderCheckpointTest`, `IndexBuilderConcurrencyTest`,
//! `IndexBuilderFixtureTest`, `IndexBuilderHistoryBatchTest`, `IndexBuilderListenerTest`,
//! `IndexBuilderNativeTest`, `IndexBuilderReindexConcurrencyTest`, and
//! `IndexBuilderReindexTargetedTest`.

use std::collections::BTreeMap;
use std::error::Error;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::thread;
use std::time::{Duration, Instant};

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::content::{
    CasResult, ContentEntry, ContentStat, ContentStore, CreateResult, ScanResult, StoreRead,
    TreePath, WatchCallbacks, WatchHandle,
};
use plainbase_domain::discussion::{
    Actor, Anchor, AnchorSelection, Author, AuthorKind, DiscussionCodec, DiscussionId,
    DiscussionIndex, DiscussionRecord, DiscussionRecordFields, DiscussionRows, DiscussionStatus,
    EntryName, EntryPut, FrontmatterExtras, PageRef, Quote, QuoteCapture, StoreWrite,
};
use plainbase_domain::history::{
    Commit, CommitIdentity, CommitOutcome, FileDiff, HistoryChange, HistoryError, HistoryProvider,
};
use plainbase_domain::kt::{self, SystemClock};
use plainbase_domain::page::{
    Frontmatter, FrontmatterParser, IndexedPage, PageId, PageIndex, PageIndexView,
};
use plainbase_domain::principal::{EditGrant, SubjectKey};
use plainbase_domain::render::{MarkdownRenderer, RenderedPage};
use plainbase_domain::repository::{
    NoRetirements, NoTopology, PageCheckpointRepository, StoreError, UrlAliasRepository,
};
use plainbase_domain::root::{
    BindingLatch, ObservationEpoch, RootAvailability, RootConvergence, RootLimbo, RootName,
    RootedPageId, RootedPath,
};
use plainbase_domain::search::{
    PageDocuments, PageSearchState, PageStreamError, RebuildError, SearchProvider, SearchQuery,
    SearchResults,
};
use plainbase_domain::service::{
    AnchorPrecompute, AnchorPrecomputePorts, CitationFactory, DiscussionPublicationSignal,
    FrontmatterPatcher, IndexBuilder, IndexBuilderPorts, IndexBuilderSource, PageIdentityService,
    PageReindexListener, PublicationListener, RendererFactory, RootStoreError, SearchIndexError,
    SearchIndexer, SectionSplitter, ServiceError, UrlAliasRegistry, UuidV7IdProvider,
};
use plainbase_fs::LocalContentStore;
use plainbase_git::NoOpHistoryProvider;
use plainbase_markdown::{FrontmatterReader, PulldownRenderer};
use plainbase_store::sqldelight::{
    AppDb, DatabaseFactory, SqlDelightIdMapRepository, SqlDelightPageCheckpointRepository,
    SqlDelightUrlAliasRepository,
};
use plainbase_testkit::{
    DiscussionWorld, IndexHarness, IndexHarnessOptions, allow_all_policies, local_root,
    page_content, write_page,
};
use tempfile::TempDir;
use time::{Date, Month, OffsetDateTime};

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;

fn demo_docs() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/demo-docs"
    ))
}

#[test]
fn golden_url_set_the_complete_fixture_page_url_map_matches_a4_construction() -> TestResult {
    let h = IndexHarness::new(demo_docs())?;
    let snapshot = h.builder.rebuild()?;
    let golden = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../server/src/test/resources/golden/canonical-urls.tsv"
    ));
    let expected: BTreeMap<_, _> = kt::lines(golden)
        .filter(|line| !(kt::is_blank(line) || line.starts_with('#')))
        .map(|line| {
            let (path, url) = line
                .split_once('\t')
                .expect("canonical URL row has two columns");
            (
                canonical_url_golden_field(path),
                canonical_url_golden_field(url),
            )
        })
        .collect();
    assert_eq!(expected.len(), 41);
    let actual: BTreeMap<_, _> = snapshot
        .pages()
        .iter()
        .map(|page| {
            (
                page.path.value(),
                page.url().unwrap_or_else(|| "<no-url>".to_owned()),
            )
        })
        .collect();
    assert_eq!(actual, expected);

    // Pin these wire URLs independently so editing the golden cannot weaken the checks.
    assert_eq!(
        actual["notes/release notes 2026.md"],
        "/docs/notes/release-notes-2026"
    );
    assert_eq!(actual["notes/réunion.md"], "/docs/notes/r%C3%A9union");
    h.close()
}

fn canonical_url_golden_field(field: &str) -> String {
    // The golden spells Unicode as ASCII escapes so an editor cannot silently normalize its input.
    let mut parts = field.split("\\u{");
    let mut decoded = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let (digits, suffix) = part.split_once('}').expect("closed golden Unicode escape");
        assert!((1..=6).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_hexdigit()));
        let code_point =
            u32::from_str_radix(digits, 16).expect("hexadecimal golden Unicode escape");
        decoded.push(char::from_u32(code_point).expect("golden escape is a Unicode scalar"));
        decoded.push_str(suffix);
    }
    decoded.replace("\\t", "\t")
}

#[test]
fn every_page_has_a_stable_id_and_by_rooted_id_by_path_by_url_path_agree() -> TestResult {
    let h = IndexHarness::new(demo_docs())?;
    let snapshot = h.builder.rebuild()?;
    assert_eq!(snapshot.by_rooted_id().len(), snapshot.pages().len());
    assert_eq!(snapshot.by_path().len(), snapshot.pages().len());
    assert_eq!(snapshot.by_url_path().len(), snapshot.pages().len());

    // A second scan of the same tree must recover the IDs from the durable bindings.
    let ids = |snapshot: &PageIndex| {
        snapshot
            .pages()
            .iter()
            .map(|page| (page.path.clone(), page.id))
            .collect::<IndexMap<_, _>>()
    };
    let rebuilt = h.builder.rebuild()?;
    assert_eq!(ids(&rebuilt), ids(&snapshot));
    h.close()
}

#[test]
fn notes_deeply_nested_folder_treasure_md_is_nested_correctly_with_the_full_slugified_url()
-> TestResult {
    let h = IndexHarness::new(demo_docs())?;
    let snapshot = h.builder.rebuild()?;
    let treasure = &snapshot.by_path()
        [&main_path(TreePath::require("notes/deeply/nested/folder/treasure.md")?)];
    assert_eq!(
        treasure.url().as_deref(),
        Some("/docs/notes/deeply/nested/folder/treasure")
    );
    assert_eq!(
        &snapshot.by_url_path()
            [&main_path(TreePath::require("notes/deeply/nested/folder/treasure")?)],
        treasure,
    );
    h.close()
}

#[test]
fn redirect_from_on_deploy_guide_registers_an_alias_through_the_same_url_construction() -> TestResult
{
    let h = IndexHarness::new(demo_docs())?;
    let snapshot = h.builder.rebuild()?;
    let deploy_guide =
        &snapshot.by_path()[&main_path(TreePath::require("guides/deploy-guide.md")?)];
    let alias = main_path(TreePath::require("old/deployment")?);
    assert_eq!(h.registry.find(&alias), Some(deploy_guide.rooted()));
    // The alias has to survive in the repository beyond the registry's in-memory view.
    assert_eq!(h.aliases.find(&alias)?, Some(deploy_guide.rooted()));
    h.close()
}

#[test]
fn one_pass_each_file_read_once_frontmatter_values_parsed_once_and_each_page_rendered_once()
-> TestResult {
    let root = demo_docs();
    let reads = Arc::new(Mutex::new(IndexMap::new()));
    let recorded_reads = Arc::clone(&reads);
    // Only the classified seam can distinguish a missing file from a downed root.
    let store = LocalStoreProbe::with_classified_read(root, move |store, path| {
        *recorded_reads
            .lock()
            .unwrap()
            .entry(path.clone())
            .or_insert(0) += 1;
        store.read_classified(path)
    })?;
    let parses = Arc::new(CountingFrontmatterParser::default());
    let renders = Arc::new(RenderCounts::default());
    let h = IndexHarness::with_options(
        root,
        IndexHarnessOptions {
            content_store: Some(Arc::new(store)),
            frontmatter_parser: Some(parses.clone()),
            renderer_factory: Some(counting_renderer(renders.clone())),
            ..IndexHarnessOptions::default()
        },
    )?;
    let snapshot = h.builder.rebuild()?;
    let pages = snapshot.pages();
    assert!(!pages.is_empty());
    let reads = reads.lock().unwrap();
    assert_eq!(reads.len(), pages.len());
    assert!(reads.values().all(|&count| count == 1), "{reads:?}");
    // The renderer only detects the body boundary. Parsed values enter the page through this seam.
    assert_eq!(parses.0.load(Ordering::Relaxed), pages.len());
    let renders = renders.lock().unwrap();
    assert_eq!(renders.len(), pages.len());
    assert!(renders.values().all(|&count| count == 1), "{renders:?}");
    for page in pages {
        assert!(
            reads.contains_key(&page.path),
            "missing read for {}",
            page.path
        );
    }
    h.close()
}

#[derive(Default)]
struct CountingFrontmatterParser(AtomicUsize);

impl FrontmatterParser for CountingFrontmatterParser {
    fn parse(&self, source: &[u8]) -> Frontmatter {
        self.0.fetch_add(1, Ordering::Relaxed);
        FrontmatterReader.parse(source)
    }
}

#[test]
fn a_page_removed_between_the_tree_walk_and_its_classified_read_is_skipped_without_minting_identity()
-> TestResult {
    let root = tempfile::tempdir()?;
    let page = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/index-builder/vanished.md"
    ));
    write_page(root.path(), "vanished.md", page)?;
    let read = Arc::new(AtomicBool::new(false));
    let observed_read = Arc::clone(&read);
    let store = LocalStoreProbe::with_classified_read(root.path(), move |_, path| {
        assert_eq!(path.value(), "vanished.md");
        observed_read.store(true, Ordering::Relaxed);
        Ok(StoreRead::NoBytes)
    })?;
    let h = IndexHarness::with_options(
        root.path(),
        IndexHarnessOptions {
            content_store: Some(Arc::new(store)),
            ..IndexHarnessOptions::default()
        },
    )?;
    let snapshot = h.builder.rebuild()?;
    assert!(read.load(Ordering::Relaxed));
    assert!(snapshot.pages().is_empty());
    assert!(h.id_map.bindings()?.is_empty());
    h.close()
}

#[test]
fn a_root_that_disappears_during_page_reads_carries_its_last_good_section_and_becomes_unavailable()
-> TestResult {
    let root = tempfile::tempdir()?;
    let page = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/index-builder/doc.md"
    ));
    write_page(root.path(), "doc.md", page)?;
    let root_down = Arc::new(AtomicBool::new(false));
    let read_root_down = Arc::clone(&root_down);
    let store = LocalStoreProbe::with_classified_read(root.path(), move |store, path| {
        if read_root_down.load(Ordering::Relaxed) {
            Ok(StoreRead::RootDown)
        } else {
            store.read_classified(path)
        }
    })?;
    let h = IndexHarness::with_options(
        root.path(),
        IndexHarnessOptions {
            content_store: Some(Arc::new(store)),
            ..IndexHarnessOptions::default()
        },
    )?;
    let first = h.builder.rebuild()?;
    assert_eq!(first.pages().len(), 1);
    assert!(h.availability.current().is_available(&RootName::PRIMARY));
    root_down.store(true, Ordering::Relaxed);

    let carried = h.builder.rebuild()?;
    assert_eq!(carried.pages(), first.pages());
    assert!(!h.availability.current().is_available(&RootName::PRIMARY));
    h.close()
}

#[test]
fn rebuild_calls_last_commits_exactly_once_regardless_of_page_count_never_log_per_page()
-> TestResult {
    for n in [3, 30] {
        let root = tempfile::tempdir()?;
        seed_numbered_pages(root.path(), n)?;
        let history = Arc::new(CountingHistoryProvider::default());
        let h = IndexHarness::with_options(
            root.path(),
            IndexHarnessOptions {
                history: Some(history.clone()),
                ..IndexHarnessOptions::default()
            },
        )?;
        assert_eq!(h.builder.rebuild()?.pages().len(), n);
        let calls = history.calls.lock().unwrap();
        assert_eq!(calls.last_commits, 1, "{n} pages");
        assert!(calls.logs.is_empty(), "{n} pages: {:?}", calls.logs);
        h.close()?;
    }
    Ok(())
}

#[test]
fn reindex_target_does_one_bounded_log_path_1_lookup_never_an_unbounded_last_commits_scan()
-> TestResult {
    for n in [3, 30] {
        let root = tempfile::tempdir()?;
        seed_numbered_pages(root.path(), n)?;
        let history = Arc::new(CountingHistoryProvider::default());
        let h = IndexHarness::with_options(
            root.path(),
            IndexHarnessOptions {
                history: Some(history.clone()),
                ..IndexHarnessOptions::default()
            },
        )?;
        let snapshot = h.builder.rebuild()?;
        let target = &snapshot.pages()[0];
        *history.calls.lock().unwrap() = HistoryCalls::default();
        let edited = format!("---\ntitle: Page 0\n---\n\n# Page 0\n\nnow {n}.\n");
        write_page(root.path(), &target.path.value(), &edited)?;

        h.builder.reindex(&RootedPath {
            root: target.root.clone(),
            path: target.path.clone(),
        })?;

        // A single lookup could still buffer the entire history, so assert its limit too.
        let calls = history.calls.lock().unwrap();
        assert_eq!(calls.logs, [(target.path.clone(), Some(1))], "{n} pages");
        assert_eq!(calls.last_commits, 0, "{n} pages");
        h.close()?;
    }
    Ok(())
}

#[test]
fn reindex_target_re_renders_exactly_one_page_and_shares_every_other_page_instance() -> TestResult {
    let h = ReindexHarness::new(5, Vec::new())?;
    h.builder.rebuild()?;
    let before = h.builder.current();
    let target = &before.pages()[0];
    h.renders.lock().unwrap().clear();

    let edited = "---\ntitle: Page 0\n---\n\n# Page 0\n\nedited.\n";
    write_page(h.root.path(), &target.path.value(), edited)?;
    let after = h.builder.reindex(&main_path(target.path.clone()))?;

    assert_eq!(
        *h.renders.lock().unwrap(),
        IndexMap::from([(target.path.clone(), 1)])
    );
    assert_eq!(after.page_at(&target.rooted()).unwrap().markdown, edited);
    // Reuse the published page objects outside the one being saved.
    for page in before.pages().iter().filter(|page| page.id != target.id) {
        assert!(Arc::ptr_eq(after.page_at(&page.rooted()).unwrap(), page));
    }
    h.index.close()
}

#[test]
fn reindexs_render_search_and_checkpoint_work_are_independent_of_corpus_size() -> TestResult {
    for n in [3, 30] {
        let h = ReindexHarness::new(n, Vec::new())?;
        let before = h.builder.rebuild()?;
        let target = &before.pages()[0];
        h.renders.lock().unwrap().clear();
        *h.search.calls.lock().unwrap() = SearchCalls::default();
        h.checkpoint.replaces.store(0, Ordering::Relaxed);
        let edited = format!("---\ntitle: Page 0\n---\n\n# Page 0\n\nnow {n}.\n");
        write_page(h.root.path(), &target.path.value(), &edited)?;

        h.builder.reindex(&main_path(target.path.clone()))?;

        // These counters bound the collaborator work, even if publishing a snapshot costs more.
        assert_eq!(h.renders.lock().unwrap().values().sum::<usize>(), 1);
        assert_eq!(
            *h.search.calls.lock().unwrap(),
            SearchCalls {
                index_sizes: vec![1],
                point_reads: 1,
                ..SearchCalls::default()
            },
        );
        // URL-changing edits use a full rebuild, so this path can leave the checkpoint alone.
        assert_eq!(h.checkpoint.replaces.load(Ordering::Relaxed), 0);
        h.index.close()?;
    }
    Ok(())
}

#[test]
fn a_full_rebuild_does_write_the_checkpoint_once_proving_the_reindex_asymmetry() -> TestResult {
    let h = ReindexHarness::new(4, Vec::new())?;
    h.builder.rebuild()?;
    assert_eq!(h.checkpoint.replaces.load(Ordering::Relaxed), 1);
    h.index.close()
}

#[test]
fn reindex_throws_illegal_state_exception_on_a_vanished_save_path_page_never_a_silent_no_op()
-> TestResult {
    let h = ReindexHarness::new(2, Vec::new())?;
    h.builder.rebuild()?;

    let error = h
        .builder
        .reindex(&main_path(TreePath::require("gone.md")?))
        .unwrap_err();
    assert!(matches!(error, ServiceError::Internal(_)));
    assert_eq!(
        error.to_string(),
        "reindex(RootedPath(root=docs, path=gone.md)): page not in the published snapshot \
         \u{2014} a save-path invariant violation",
    );
    h.index.close()
}

#[test]
fn a_page_save_precomputes_that_page_with_watcher_events_disabled() -> TestResult {
    let signal = Arc::new(DiscussionPublicationSignal::default());
    let h = ReindexHarness::new(2, vec![signal.clone()])?;
    let before = h.builder.rebuild()?;
    let target = &before.pages()[0];
    let original = fs::read(h.root.path().join(target.path.value()))?;
    let quote = "body 0.";
    // The fixture is ASCII, so the JVM string offset is also the raw byte offset.
    let start = std::str::from_utf8(&original)?.find(quote).unwrap();
    let id = DiscussionId::require("01900000-0000-7000-8000-000000000151")?;
    let marker = DiscussionRecord::new(DiscussionRecordFields {
        id: id.clone(),
        page: PageRef {
            page_id: target.id,
            path: target.path.clone(),
        },
        status: DiscussionStatus::Open,
        created: Date::from_calendar_date(2026, Month::September, 26)?
            .with_hms(10, 0, 0)?
            .assume_utc(),
        started_by: Author {
            actor: Actor {
                subject: SubjectKey::new("index-reindex", "starter")?,
                label: "Starter".to_owned(),
            },
            kind: AuthorKind::Human,
        },
        status_change: None,
        anchor: Anchor::Quote(Quote {
            content_hash: CitationFactory.content_hash(&original),
            commit: None,
            capture: QuoteCapture::at(
                &original,
                start,
                start + quote.len(),
                &[],
                AnchorSelection::Narrowed,
            )?,
        }),
        reattachment: None,
        extras: FrontmatterExtras::NONE,
    })?;

    let world = DiscussionWorld::new()?;
    let store = h.index.stores(&RootName::PRIMARY)?;
    let builder = Arc::downgrade(&h.builder);
    let precompute = AnchorPrecompute::new(AnchorPrecomputePorts {
        rows: world.rows.clone(),
        discussions: world.store.clone(),
        contents: Box::new(move |_| Ok(store.clone())),
        full_reads: world.full_reads.clone(),
        absence: h.index.absence.clone(),
        sync: world.sync.clone(),
        availability: h.index.availability.clone(),
        // The builder owns the signal, so precompute must not retain a strong reference back to it.
        current: Box::new(move || builder.upgrade().unwrap().current()),
        alarm: world.alarm.clone(),
    });
    signal.attach(precompute.clone());
    assert!(matches!(
        world.store.create_files(
            &world.root,
            &id,
            vec![EntryPut {
                name: EntryName::Marker,
                bytes: DiscussionCodec::encode_discussion(&marker)?,
            }],
        )?,
        StoreWrite::Written(_)
    ));
    world.index.publish(&world.root, &id, false, &mut || {
        world.store.read(&world.root, &id, None)
    })?;

    // Only the targeted notification can schedule this pass. No watcher or full-pass signal is wired.
    let edited = "---\ntitle: Edited\n---\n\n# Edited\n\nbody 0.\npage save value.\n";
    write_page(h.root.path(), &target.path.value(), edited)?;
    h.builder.reindex(&main_path(target.path.clone()))?;
    world.alarm.run_next(None)?;

    assert_eq!(
        h.builder
            .current()
            .page_at(&target.rooted())
            .unwrap()
            .markdown,
        edited,
    );
    assert_eq!(
        world.rows.cached(&world.root, &id)?.unwrap().page_hash,
        CitationFactory.content_hash(edited.as_bytes()),
    );
    precompute.close()?;
    world.close()?;
    h.index.close()
}

#[test]
fn a_failing_search_sync_never_loses_the_page_precompute() -> TestResult {
    let enqueued = Arc::new(RecordedReindexes::default());
    let h = ReindexHarness::new(2, vec![enqueued.clone()])?;
    let before = h.builder.rebuild()?;
    let target = &before.pages()[0];
    let edited = "# Search failure\n\nnew page bytes.\n";
    write_page(h.root.path(), &target.path.value(), edited)?;
    h.search.fail_index.store(true, Ordering::Relaxed);

    let error = h
        .builder
        .reindex(&main_path(target.path.clone()))
        .unwrap_err();

    assert!(matches!(
        error,
        ServiceError::Internal(cause)
            if matches!(cause.downcast_ref::<SearchIndexError>(),
                Some(SearchIndexError::Store(failure)) if failure.to_string() == "search sync failed")
    ));
    assert_eq!(*enqueued.0.lock().unwrap(), vec![target.rooted()]);
    assert_eq!(
        h.builder
            .current()
            .page_at(&target.rooted())
            .unwrap()
            .markdown,
        edited,
    );
    h.index.close()
}

#[test]
fn a_reindex_cannot_regress_the_engine_behind_a_concurrent_watcher_rebuilds_newer_snapshot()
-> TestResult {
    let dir = tempfile::tempdir()?;
    let old = "---\ntitle: Old\n---\n\n# Old\n\nstaleterm only here.\n";
    let fresh = "---\ntitle: Old\n---\n\n# Old\n\nfreshterm only now.\n";
    write_page(dir.path(), "old.md", old)?;
    let (scan_entered, wait_for_scan) = mpsc::channel();
    let (release_scan, wait_for_release) = mpsc::channel();
    let h = IndexHarness::with_options(
        dir.path(),
        IndexHarnessOptions {
            content_store: Some(Arc::new(LocalStoreProbe {
                store: LocalContentStore::new(dir.path().to_owned())?,
                scan_gate: Some(Arc::new(ScanGate {
                    paused_scan: 1,
                    scans: AtomicUsize::new(0),
                    scan_entered,
                    wait_for_release: Mutex::new(wait_for_release),
                })),
                read_classified: LocalContentStore::read_classified,
            })),
            ..IndexHarnessOptions::default()
        },
    )?;
    h.builder.rebuild()?;
    let total = |text: &str| {
        h.search_provider
            .search(&SearchQuery::new(text.to_owned(), 20, 0))
            .map(|results| results.total)
    };
    assert_eq!(total("staleterm")?, 1);
    write_page(dir.path(), "old.md", fresh)?;

    thread::scope(|scope| -> TestResult {
        let release_watcher = release_scan;
        let watcher = scope.spawn(|| h.builder.rebuild());
        assert_eq!(wait_for_scan.recv_timeout(THREAD_BOUND)?, 0);
        assert_eq!(wait_for_scan.recv_timeout(THREAD_BOUND)?, 1);
        let (reindex_started, wait_for_reindex) = mpsc::sync_channel(0);
        let (reindex_done, wait_for_done) = mpsc::channel();
        let builder = &h.builder;
        let reindex = scope.spawn(move || {
            reindex_started.send(()).unwrap();
            let result = builder.rebuild_search_index();
            let _ = reindex_done.send(());
            result
        });
        wait_for_reindex.recv_timeout(THREAD_BOUND)?;
        // The watcher holds the `IndexBuilder::monitor()` lock at scan entry, before it can sync fresh bytes.
        // A search rebuild that can finish here would have used the old published snapshot.
        let while_watcher_is_parked = wait_for_done.recv_timeout(Duration::from_millis(250));
        release_watcher.send(())?;
        assert_eq!(while_watcher_is_parked, Err(RecvTimeoutError::Timeout));
        wait_for_done.recv_timeout(THREAD_BOUND)?;
        watcher.join().unwrap()?;
        reindex.join().unwrap()?;
        Ok(())
    })?;

    assert_eq!(h.builder.current().pages()[0].markdown, fresh);
    assert_eq!(total("freshterm")?, 1);
    assert_eq!(total("staleterm")?, 0);
    h.close()
}

#[test]
fn rebuild_publishes_a_snapshot_with_canonical_urls_and_a_rescan_after_a_move_records_the_alias()
-> TestResult {
    let content = tempfile::tempdir()?;
    write_page(content.path(), "docs/start.md", START_MD)?;
    let h = IndexHarness::new(content.path())?;
    let first = h.builder.rebuild()?;
    assert_eq!(first.pages().len(), 1);
    let page = &first.pages()[0];
    assert_eq!(page.url().as_deref(), Some("/docs/docs/start"));
    assert!(Arc::ptr_eq(&first, &h.builder.current()));

    // A rescan must keep the materialized identity and remember the old canonical path.
    fs::create_dir(content.path().join("archive"))?;
    fs::rename(
        content.path().join("docs/start.md"),
        content.path().join("archive/start.md"),
    )?;
    let second = h.builder.rebuild()?;
    let old = main_path(TreePath::require("docs/start")?);
    assert_eq!(
        second.page_at(&page.rooted()).unwrap().url().as_deref(),
        Some("/docs/archive/start"),
    );
    assert!(h.registry.find(&old).is_some());
    assert_eq!(h.aliases.find(&old)?, Some(page.rooted()));
    h.close()
}

const START_MD: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/index-builder/start.md"
));

#[test]
fn a_materialized_page_moved_while_the_server_was_down_records_its_alias_from_the_checkpoint_the_old_url_301s()
-> TestResult {
    let root = tempfile::tempdir()?;
    write_page(root.path(), "docs/start.md", START_MD)?;
    let h = RestartableHarness::new(root.path())?;
    h.start_process()?.0.rebuild()?;
    let id = start_page_id()?;
    let old = TreePath::require("docs/start")?;
    assert_eq!(
        h.checkpoints.load(),
        IndexMap::from([(id.clone(), Some(old.clone()))]),
    );

    move_to_archive(root.path(), "start.md")?;
    let (builder, registry) = h.start_process()?;
    assert!(Arc::ptr_eq(&builder.current(), &PageIndex::empty()));
    let snapshot = builder.rebuild()?;
    assert_eq!(
        snapshot.page_at(&id).unwrap().url().as_deref(),
        Some("/docs/archive/start"),
    );
    let old = main_path(old);
    assert_eq!(h.aliases.find(&old)?, Some(id.clone()));
    assert_eq!(registry.find(&old), Some(id));
    h.close()
}

#[test]
fn companion_5_2_trade_off_pinned_an_unmaterialized_page_moved_while_down_gets_a_fresh_id_and_no_alias()
-> TestResult {
    let root = tempfile::tempdir()?;
    let loose = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/index-builder/loose.md"
    ));
    write_page(root.path(), "docs/loose.md", loose)?;
    let h = RestartableHarness::new(root.path())?;
    let old = main_path(TreePath::require("docs/loose")?);
    let first_id = h.start_process()?.0.rebuild()?.by_url_path()[&old].id;

    move_to_archive(root.path(), "loose.md")?;
    let restarted = h.start_process()?.0.rebuild()?;
    let moved = main_path(TreePath::require("archive/loose")?);
    // Before materialization, the binding is keyed by file path, so the moved file gets a new id.
    assert_ne!(restarted.by_url_path()[&moved].id, first_id);
    assert_eq!(h.aliases.find(&old)?, None);
    h.close()
}

#[test]
fn advisory_a_checkpoint_deleted_before_startup_degrades_to_exactly_the_pre_phase_2_behavior()
-> TestResult {
    let root = tempfile::tempdir()?;
    write_page(root.path(), "docs/start.md", START_MD)?;
    let h = RestartableHarness::new(root.path())?;
    h.start_process()?.0.rebuild()?;
    h.checkpoints.replace(&IndexMap::new())?;

    move_to_archive(root.path(), "start.md")?;
    let snapshot = h.start_process()?.0.rebuild()?;
    let id = start_page_id()?;
    // The checkpoint helps recover a move alias. Indexing the current file does not depend on it.
    assert_eq!(
        snapshot.page_at(&id).unwrap().url().as_deref(),
        Some("/docs/archive/start"),
    );
    assert_eq!(
        h.aliases
            .find(&main_path(TreePath::require("docs/start")?))?,
        None
    );
    h.close()
}

#[test]
fn advisory_garbage_checkpoint_rows_load_as_the_empty_checkpoint_rebuild_succeeds_no_alias_no_error()
-> TestResult {
    let root = tempfile::tempdir()?;
    write_page(root.path(), "docs/start.md", START_MD)?;
    let h = RestartableHarness::new(root.path())?;
    h.start_process()?.0.rebuild()?;
    assert_eq!(h.checkpoints.load().len(), 1);
    // A three-byte id cannot decode. One invalid row discards the entire advisory checkpoint.
    h.app_db.autocommit(|connection| {
        connection
            .prepare_cached("INSERT INTO page_checkpoint(id, root, url_path) VALUES (x'BADBAD', 'main', 'docs/start')")
            .and_then(|mut statement| statement.execute([]))
            .map_err(|error| StoreError::caused_by(error.to_string(), error))
    })?;
    assert!(h.checkpoints.load().is_empty());

    move_to_archive(root.path(), "start.md")?;
    let snapshot = h.start_process()?.0.rebuild()?;
    assert_eq!(
        snapshot
            .page_at(&start_page_id()?)
            .unwrap()
            .url()
            .as_deref(),
        Some("/docs/archive/start"),
    );
    assert_eq!(
        h.aliases
            .find(&main_path(TreePath::require("docs/start")?))?,
        None
    );
    h.close()
}

#[test]
fn the_checkpoint_listener_upserts_on_every_publish_with_collision_losers_checkpointed_as_null()
-> TestResult {
    let root = tempfile::tempdir()?;
    let spaced = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/index-builder/spaced.md"
    ));
    let hyphenated = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/index-builder/hyphenated.md"
    ));
    write_page(root.path(), "a b.md", spaced)?;
    write_page(root.path(), "a-b.md", hyphenated)?;
    let h = RestartableHarness::new(root.path())?;
    let first = h.start_process()?.0.rebuild()?;
    let winner = &first.by_path()[&main_path(TreePath::require("a b.md")?)];
    let loser = &first.by_path()[&main_path(TreePath::require("a-b.md")?)];
    let expected = IndexMap::from([
        (winner.rooted(), Some(TreePath::require("a-b")?)),
        (loser.rooted(), None),
    ]);
    assert_eq!(h.checkpoints.load(), expected);

    // Missing from a scan is insufficient to retire a binding. Keep its checkpoint so a later
    // scan can recover the page and retain its move history.
    fs::remove_file(root.path().join("a-b.md"))?;
    h.start_process()?.0.rebuild()?;
    assert_eq!(h.checkpoints.load(), expected);
    h.close()
}

fn start_page_id() -> TestResult<RootedPageId> {
    Ok(RootedPageId {
        root: RootName::PRIMARY,
        id: PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?,
    })
}

fn move_to_archive(root: &Path, name: &str) -> std::io::Result<()> {
    // Creating the target directory here guarantees rename cannot replace a pre-existing file.
    fs::create_dir(root.join("archive"))?;
    fs::rename(
        root.join("docs").join(name),
        root.join("archive").join(name),
    )
}

#[derive(Debug)]
struct RestartableHarness<'a> {
    root: &'a Path,
    app_db: Arc<AppDb>,
    aliases: Arc<SqlDelightUrlAliasRepository>,
    checkpoints: Arc<SqlDelightPageCheckpointRepository>,
}

impl<'a> RestartableHarness<'a> {
    fn new(root: &'a Path) -> TestResult<Self> {
        let app_db = Arc::new(DatabaseFactory::create_in_memory_driver()?);
        Ok(Self {
            root,
            aliases: Arc::new(SqlDelightUrlAliasRepository::new(app_db.clone())),
            checkpoints: Arc::new(SqlDelightPageCheckpointRepository::new(app_db.clone())),
            app_db,
        })
    }

    // Durable state spans the simulated restart. The builder and alias cache are fresh each time.
    fn start_process(&self) -> TestResult<(IndexBuilder, Arc<UrlAliasRegistry>)> {
        let root = local_root("docs", self.root, true)?;
        let available_roots = [root.name.clone()];
        let source = IndexBuilderSource::new(
            root,
            Arc::new(LocalContentStore::new(self.root.to_owned())?),
            Arc::new(NoOpHistoryProvider),
        );
        let registry = Arc::new(UrlAliasRegistry::new(self.aliases.clone())?);
        let checkpoints: Arc<dyn PageCheckpointRepository> = self.checkpoints.clone();
        let retirements = Arc::new(NoRetirements);
        let builder = IndexBuilder::new(
            vec![source],
            &|_| 0,
            IndexBuilderPorts {
                frontmatter_parser: Arc::new(FrontmatterReader),
                renderer_factory: Arc::new(|view| Box::new(PulldownRenderer::new(view))),
                identity: Arc::new(PageIdentityService::new(Arc::new(UuidV7IdProvider))),
                patcher: Arc::new(FrontmatterPatcher::default()),
                id_map: Arc::new(SqlDelightIdMapRepository::new(self.app_db.clone())),
                alias_registry: registry.clone(),
                checkpoint: self.checkpoints.clone(),
                citations: CitationFactory,
                registered_roots: available_roots.iter().cloned().collect(),
                listeners: vec![publication_listener(move |snapshot, retired| {
                    Ok(checkpoints.replace_from(snapshot, retired)?)
                })],
                page_listeners: Vec::new(),
                search_indexer: None,
                availability: Arc::new(RootAvailability::new(Arc::new(SystemClock))),
                retirements: retirements.clone(),
                limbo: Arc::new(RootLimbo::default()),
                epochs: Arc::new(ObservationEpoch::new(
                    retirements,
                    Arc::new(RootConvergence::new()),
                )),
                bindings: Arc::new(BindingLatch::new(Arc::new(NoTopology))),
                policies: allow_all_policies(available_roots),
            },
        )?;
        Ok((builder, registry))
    }

    fn close(self) -> TestResult {
        Ok(self.app_db.close()?)
    }
}

#[test]
fn concurrent_readers_always_see_a_complete_old_or_new_snapshot_across_rebuilds() -> TestResult {
    let root = tempfile::tempdir()?;
    for n in 0..40 {
        write_page(
            root.path(),
            &format!("docs/page-{n:03}.md"),
            &page_content(n),
        )?;
    }
    let h = IndexHarness::new(root.path())?;
    assert_eq!(h.builder.rebuild()?.pages().len(), 40);

    let stop = AtomicBool::new(false);
    thread::scope(|scope| -> TestResult {
        let stop_on_exit = StopReaders(&stop);
        let (started, wait_for_start) = mpsc::channel();
        let readers: Vec<_> = (0..4)
            .map(|_| {
                let started = started.clone();
                let builder = &h.builder;
                let stop = &stop;
                scope.spawn(move || {
                    started.send(()).unwrap();
                    let mut reads = 0usize;
                    while !stop.load(Ordering::Acquire) {
                        let snapshot = builder.current();
                        let pages = snapshot.pages();
                        // A torn snapshot would break these invariants.
                        assert!(matches!(pages.len(), 40 | 80), "page count {}", pages.len());
                        assert_eq!(snapshot.by_rooted_id().len(), pages.len());
                        assert_eq!(snapshot.by_path().len(), pages.len());
                        assert_eq!(snapshot.by_url_path().len(), pages.len());
                        for page in pages {
                            let path = RootedPath {
                                root: page.root.clone(),
                                path: page.path.clone(),
                            };
                            assert!(Arc::ptr_eq(page, &snapshot.by_path()[&path]));
                        }
                        reads += 1;
                        thread::yield_now();
                    }
                    reads
                })
            })
            .collect();
        drop(started);
        for _ in 0..4 {
            wait_for_start.recv_timeout(THREAD_BOUND)?;
        }

        // Alternate between two complete trees while the readers keep taking snapshots.
        for round in 0..6 {
            for n in 40..80 {
                let path = format!("docs/page-{n:03}.md");
                if round % 2 == 0 {
                    write_page(root.path(), &path, &page_content(n))?;
                } else {
                    fs::remove_file(root.path().join(path))?;
                }
            }
            h.builder.rebuild()?;
        }
        drop(stop_on_exit);
        let reads: usize = readers
            .into_iter()
            .map(|reader| reader.join().unwrap())
            .sum();
        assert!(reads > 0, "readers never observed a snapshot");
        Ok(())
    })?;
    h.close()
}

struct StopReaders<'a>(&'a AtomicBool);

impl Drop for StopReaders<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[test]
fn rebuilds_serialize_a_slow_earlier_rebuild_cannot_clobber_a_later_one() -> TestResult {
    let root = tempfile::tempdir()?;
    let page = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/index-builder/page.md"
    ));
    write_page(root.path(), "page.md", page)?;
    let (scan_entered, wait_for_scan) = mpsc::channel();
    let (release_scan, wait_for_release) = mpsc::channel();
    let gate = Arc::new(ScanGate {
        paused_scan: 0,
        scans: AtomicUsize::new(0),
        scan_entered,
        wait_for_release: Mutex::new(wait_for_release),
    });
    let h = IndexHarness::with_options(
        root.path(),
        IndexHarnessOptions {
            content_store: Some(Arc::new(LocalStoreProbe {
                store: LocalContentStore::new(root.path().to_owned())?,
                scan_gate: Some(gate.clone()),
                read_classified: LocalContentStore::read_classified,
            })),
            ..IndexHarnessOptions::default()
        },
    )?;
    thread::scope(|scope| -> TestResult {
        let release_first = release_scan;
        let first = scope.spawn(|| h.builder.rebuild());
        assert_eq!(wait_for_scan.recv_timeout(THREAD_BOUND)?, 0);
        let (started, wait_for_start) = mpsc::sync_channel(0);
        let builder = &h.builder;
        let second = scope.spawn(move || {
            started.send(()).unwrap();
            builder.rebuild()
        });
        wait_for_start.recv_timeout(THREAD_BOUND)?;

        // Rust threads expose no monitor-blocked state. Observe whether the second call reaches
        // the real store while the first scan still holds the `IndexBuilder::monitor()` lock.
        let before_release = wait_for_scan.recv_timeout(Duration::from_millis(250));
        release_first.send(())?;
        assert_eq!(before_release, Err(RecvTimeoutError::Timeout));
        assert_eq!(wait_for_scan.recv_timeout(THREAD_BOUND)?, 1);
        first.join().unwrap()?;
        let second = second.join().unwrap()?;
        assert_eq!(gate.scans.load(Ordering::Relaxed), 2);
        assert!(Arc::ptr_eq(&h.builder.current(), &second));
        Ok(())
    })?;
    h.close()
}

#[test]
fn a_1000_page_corpus_indexes_in_under_5_seconds() -> TestResult {
    let root = tempfile::tempdir()?;
    for n in 0..1000 {
        write_page(
            root.path(),
            &format!("section-{:02}/page-{n:03}.md", n % 10),
            &page_content(n),
        )?;
    }
    let h = IndexHarness::new(root.path())?;
    let started = Instant::now();
    let count = h.builder.rebuild()?.pages().len();
    let elapsed = started.elapsed();
    assert_eq!(count, 1000);
    assert!(elapsed.as_millis() < 5000, "indexing took {elapsed:?}");
    h.close()
}

#[test]
fn listeners_receive_the_snapshot_that_was_just_published_after_publication() -> TestResult {
    let root = tempfile::tempdir()?;
    seed_listener_pages(root.path())?;
    let builder_slot = Arc::new(OnceLock::<Weak<IndexBuilder>>::new());
    let observed = Arc::new(Mutex::new(Vec::new()));
    let callback_builder = builder_slot.clone();
    let callback_observed = observed.clone();
    let h = IndexHarness::with_options(
        root.path(),
        IndexHarnessOptions {
            listeners: vec![publication_listener(move |snapshot, _| {
                // Read through the public holder from inside the listener to check the order.
                let current = callback_builder.get().unwrap().upgrade().unwrap().current();
                callback_observed
                    .lock()
                    .unwrap()
                    .push((snapshot.clone(), current));
                Ok(())
            })],
            ..IndexHarnessOptions::default()
        },
    )?;
    builder_slot.set(Arc::downgrade(&h.builder)).unwrap();
    let first = h.builder.rebuild()?;
    {
        let seen = observed.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert!(Arc::ptr_eq(&seen[0].0, &first));
        assert!(Arc::ptr_eq(&seen[0].1, &first));
    }
    let second = h.builder.rebuild()?;
    let seen = observed.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert!(Arc::ptr_eq(&seen[1].0, &second));
    assert!(Arc::ptr_eq(&seen[1].1, &second));
    assert!(!Arc::ptr_eq(&seen[1].0, &seen[0].0));
    h.close()
}

#[test]
fn exception_policy_a_throwing_listener_is_contained_rebuild_returns_the_snapshot_stands_later_listeners_run()
-> TestResult {
    let root = tempfile::tempdir()?;
    seed_listener_pages(root.path())?;
    let observed = Arc::new(Mutex::new(None));
    let callback_observed = observed.clone();
    let h = IndexHarness::with_options(
        root.path(),
        IndexHarnessOptions {
            listeners: vec![
                publication_listener(|_, _| panic!("listener blew up (deliberately)")),
                publication_listener(
                    |_, _| Err("listener returned an error (deliberately)".into()),
                ),
                publication_listener(move |snapshot, _| {
                    *callback_observed.lock().unwrap() = Some(snapshot.clone());
                    Ok(())
                }),
            ],
            ..IndexHarnessOptions::default()
        },
    )?;
    let snapshot = h.builder.rebuild()?;
    assert!(Arc::ptr_eq(&h.builder.current(), &snapshot));
    assert_eq!(snapshot.pages().len(), 2);
    assert!(Arc::ptr_eq(
        observed.lock().unwrap().as_ref().unwrap(),
        &snapshot
    ));
    assert!(!Arc::ptr_eq(&snapshot, &PageIndex::empty()));
    h.close()
}

fn seed_listener_pages(root: &Path) -> std::io::Result<()> {
    let alpha = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/index-builder/alpha.md"
    ));
    let beta = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/index-builder/beta.md"
    ));
    write_page(root, "a.md", alpha)?;
    write_page(root, "b.md", beta)
}

fn publication_listener(
    callback: impl Fn(&Arc<PageIndex>, &IndexSet<RootedPageId>) -> TestResult + Send + Sync + 'static,
) -> Arc<dyn PublicationListener> {
    Arc::new(PublicationProbe(callback))
}

struct PublicationProbe<F>(F);

impl<F> PublicationListener for PublicationProbe<F>
where
    F: Fn(&Arc<PageIndex>, &IndexSet<RootedPageId>) -> TestResult + Send + Sync,
{
    fn published(&self, snapshot: &Arc<PageIndex>, retired: &IndexSet<RootedPageId>) -> TestResult {
        self.0(snapshot, retired)
    }
}

fn main_path(path: TreePath) -> RootedPath {
    RootedPath {
        root: RootName::PRIMARY,
        path,
    }
}

struct ReindexHarness {
    builder: Arc<IndexBuilder>,
    renders: Arc<RenderCounts>,
    search: Arc<CountingSearch>,
    checkpoint: Arc<CountingCheckpoint>,
    index: IndexHarness,
    root: TempDir,
}

impl ReindexHarness {
    fn new(n: usize, page_listeners: Vec<Arc<dyn PageReindexListener>>) -> TestResult<Self> {
        let root = tempfile::tempdir()?;
        seed_numbered_pages(root.path(), n)?;
        let index = IndexHarness::new(root.path())?;
        let renders = Arc::new(RenderCounts::default());
        let search = Arc::new(CountingSearch::default());
        let checkpoint = Arc::new(CountingCheckpoint {
            inner: index.checkpoints.clone(),
            replaces: AtomicUsize::new(0),
        });
        let retired = search.clone();
        let is_retired = search.clone();
        let whole_id_map = index.id_map.clone();
        let point_id_map = index.id_map.clone();
        let search_indexer = SearchIndexer::new(
            search.clone(),
            SectionSplitter,
            move || {
                retired.calls.lock().unwrap().whole_reads += 1;
                whole_id_map.retired_unbound_ids()
            },
            move |id| {
                is_retired.calls.lock().unwrap().point_reads += 1;
                point_id_map.is_retired_unbound(id)
            },
            index.policies.clone(),
        );
        // Use the harness's real tree and repositories with the targeted publication and work probes.
        let builder = IndexBuilder::new(
            index.actual_sources().to_vec(),
            &|_| 0,
            IndexBuilderPorts {
                frontmatter_parser: Arc::new(FrontmatterReader),
                renderer_factory: counting_renderer(renders.clone()),
                identity: index.identity.clone(),
                patcher: Arc::new(FrontmatterPatcher::default()),
                id_map: index.id_map.clone(),
                alias_registry: index.registry.clone(),
                checkpoint: checkpoint.clone(),
                citations: CitationFactory,
                registered_roots: index.policies.keys().cloned().collect(),
                listeners: vec![checkpoint.clone()],
                page_listeners,
                search_indexer: Some(Arc::new(search_indexer)),
                availability: index.availability.clone(),
                retirements: index.retirements.clone(),
                limbo: index.limbo.clone(),
                epochs: index.epochs.clone(),
                bindings: index.bindings.clone(),
                policies: index.policies.clone(),
            },
        )?;
        Ok(Self {
            builder: Arc::new(builder),
            renders,
            search,
            checkpoint,
            index,
            root,
        })
    }
}

fn seed_numbered_pages(root: &Path, n: usize) -> std::io::Result<()> {
    for i in 0..n {
        write_page(
            root,
            &format!("p{i:03}.md"),
            &format!("---\ntitle: Page {i}\n---\n\n# Page {i}\n\nbody {i}.\n"),
        )?;
    }
    Ok(())
}

#[derive(Default)]
struct HistoryCalls {
    last_commits: usize,
    logs: Vec<(TreePath, Option<i32>)>,
}

struct CountingHistoryProvider {
    calls: Mutex<HistoryCalls>,
    stub_commit: Commit,
}

impl Default for CountingHistoryProvider {
    fn default() -> Self {
        let identity = CommitIdentity {
            name: "T".to_owned(),
            email: "t@localhost".to_owned(),
        };
        Self {
            calls: Mutex::default(),
            stub_commit: Commit {
                sha: "a".repeat(40),
                author: identity.clone(),
                committer: identity,
                author_time: OffsetDateTime::UNIX_EPOCH,
                committer_time: OffsetDateTime::UNIX_EPOCH,
                message: "stub".to_owned(),
            },
        }
    }
}

impl HistoryProvider for CountingHistoryProvider {
    fn enabled(&self) -> bool {
        true
    }

    fn commit(
        &self,
        _path: &TreePath,
        _bytes: &[u8],
        _author: Option<&CommitIdentity>,
        _committer: Option<&CommitIdentity>,
    ) -> Result<Option<Commit>, HistoryError> {
        Err(HistoryError::Other(
            "rebuild and reindex must never commit".into(),
        ))
    }

    fn commit_changes(
        &self,
        _changes: &[HistoryChange],
        _message: &str,
        _author: &CommitIdentity,
        _committer: &CommitIdentity,
    ) -> Result<CommitOutcome, HistoryError> {
        Err(HistoryError::Other(
            "rebuild and reindex must never commit changes".into(),
        ))
    }

    fn last_commits(&self, paths: &[TreePath]) -> Result<IndexMap<TreePath, Commit>, HistoryError> {
        self.calls.lock().unwrap().last_commits += 1;
        Ok(paths
            .iter()
            .map(|path| (path.clone(), self.stub_commit.clone()))
            .collect())
    }

    fn log(&self, path: &TreePath, limit: Option<i32>) -> Result<Vec<Commit>, HistoryError> {
        self.calls.lock().unwrap().logs.push((path.clone(), limit));
        Ok(vec![self.stub_commit.clone()])
    }

    fn diff(&self, _from: &str, _to: &str, _path: &TreePath) -> Result<FileDiff, HistoryError> {
        Err(HistoryError::Other(
            "rebuild and reindex must never diff a page".into(),
        ))
    }

    fn prepare(&self) -> Result<(), HistoryError> {
        Ok(())
    }

    fn gate_check(&self) -> Result<(), HistoryError> {
        Ok(())
    }

    fn current_head(&self) -> Option<String> {
        None
    }

    fn is_ancestor(&self, _ancestor: &str, _descendant: &str) -> bool {
        false
    }

    fn deleted_in(&self, _from: &str, _to: &str) -> Option<IndexSet<TreePath>> {
        None
    }
}

type RenderCounts = Mutex<IndexMap<TreePath, usize>>;

fn counting_renderer(renders: Arc<RenderCounts>) -> RendererFactory {
    Arc::new(move |view: &dyn PageIndexView| {
        Box::new(CountingRenderer {
            inner: PulldownRenderer::new(view),
            renders: renders.clone(),
        })
    })
}

struct CountingRenderer<'a> {
    inner: PulldownRenderer<'a>,
    renders: Arc<RenderCounts>,
}

impl MarkdownRenderer for CountingRenderer<'_> {
    fn render(&self, path: &TreePath, source: &[u8]) -> RenderedPage {
        *self
            .renders
            .lock()
            .unwrap()
            .entry(path.clone())
            .or_default() += 1;
        self.inner.render(path, source)
    }

    fn render_fragment(&self, path: &TreePath, markdown: &str) -> String {
        self.inner.render_fragment(path, markdown)
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
struct SearchCalls {
    index_sizes: Vec<usize>,
    indexed_state: usize,
    rebuilds: usize,
    whole_reads: usize,
    point_reads: usize,
}

#[derive(Default)]
struct CountingSearch {
    calls: Mutex<SearchCalls>,
    fail_index: AtomicBool,
}

impl SearchProvider for CountingSearch {
    fn index(&self, pages: &[PageDocuments]) -> Result<(), StoreError> {
        if self.fail_index.load(Ordering::Relaxed) {
            return Err(StoreError::new("search sync failed"));
        }
        self.calls.lock().unwrap().index_sizes.push(pages.len());
        Ok(())
    }

    fn delete(&self, _ids: &[RootedPageId]) -> Result<(), StoreError> {
        Ok(())
    }

    fn search(&self, _query: &SearchQuery) -> Result<SearchResults, StoreError> {
        Ok(SearchResults {
            total: 0,
            hits: Vec::new(),
        })
    }

    fn rebuild(
        &self,
        pages: &mut dyn Iterator<Item = Result<PageDocuments, PageStreamError>>,
        _retired: Option<IndexSet<RootedPageId>>,
    ) -> Result<(), RebuildError> {
        self.calls.lock().unwrap().rebuilds += 1;
        for page in pages {
            page.map_err(RebuildError::Producer)?;
        }
        Ok(())
    }

    fn indexed_state(&self) -> Result<IndexMap<RootedPageId, PageSearchState>, StoreError> {
        self.calls.lock().unwrap().indexed_state += 1;
        Ok(IndexMap::new())
    }
}

struct CountingCheckpoint {
    inner: Arc<dyn PageCheckpointRepository>,
    replaces: AtomicUsize,
}

impl PageCheckpointRepository for CountingCheckpoint {
    fn load(&self) -> IndexMap<RootedPageId, Option<TreePath>> {
        self.inner.load()
    }

    fn replace(&self, paths: &IndexMap<RootedPageId, Option<TreePath>>) -> Result<(), StoreError> {
        self.replaces.fetch_add(1, Ordering::Relaxed);
        self.inner.replace(paths)
    }
}

impl PublicationListener for CountingCheckpoint {
    fn published(&self, snapshot: &Arc<PageIndex>, retired: &IndexSet<RootedPageId>) -> TestResult {
        Ok((self as &dyn PageCheckpointRepository).replace_from(snapshot, retired)?)
    }
}

#[derive(Default)]
struct RecordedReindexes(Mutex<Vec<RootedPageId>>);

impl PageReindexListener for RecordedReindexes {
    fn reindexed(&self, root: &RootName, page: &Arc<IndexedPage>) {
        self.0.lock().unwrap().push(RootedPageId {
            root: root.clone(),
            id: page.id,
        });
    }
}

const THREAD_BOUND: Duration = Duration::from_secs(10);

struct ScanGate {
    paused_scan: usize,
    scans: AtomicUsize,
    scan_entered: Sender<usize>,
    wait_for_release: Mutex<Receiver<()>>,
}

impl ScanGate {
    fn before_scan(&self) -> Result<(), RootStoreError> {
        let scan = self.scans.fetch_add(1, Ordering::Relaxed);
        self.scan_entered
            .send(scan)
            .map_err(|error| RootStoreError::Other(Box::new(error)))?;
        if scan == self.paused_scan {
            // The bounded wait lets the scan gate release itself on a failed run.
            self.wait_for_release
                .lock()
                .unwrap()
                .recv_timeout(THREAD_BOUND)
                .map_err(|error| RootStoreError::Other(Box::new(error)))?;
        }
        Ok(())
    }
}

struct LocalStoreProbe<R> {
    store: LocalContentStore,
    scan_gate: Option<Arc<ScanGate>>,
    read_classified: R,
}

impl<R> LocalStoreProbe<R>
where
    R: Fn(&LocalContentStore, &TreePath) -> Result<StoreRead, RootStoreError>,
{
    fn with_classified_read(root: &Path, read_classified: R) -> std::io::Result<Self> {
        Ok(Self {
            store: LocalContentStore::new(root.to_owned())?,
            scan_gate: None,
            read_classified,
        })
    }
}

impl<R> ContentStore for LocalStoreProbe<R>
where
    R: Fn(&LocalContentStore, &TreePath) -> Result<StoreRead, RootStoreError> + Send + Sync,
{
    fn scan(&self) -> Result<ScanResult, RootStoreError> {
        if let Some(gate) = &self.scan_gate {
            gate.before_scan()?;
        }
        self.store.scan()
    }

    fn available(&self) -> Result<bool, RootStoreError> {
        self.store.available()
    }

    fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.store.read(path)
    }

    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        (self.read_classified)(&self.store, path)
    }

    fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        self.store.list(dir)
    }

    fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        self.store.stat(path)
    }

    fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        self.store.write(path, bytes)
    }

    fn compare_and_swap_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError> {
        self.store
            .compare_and_swap_write(path, base_hash, bytes, hasher)
    }

    fn create_exclusive(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.store.create_exclusive(path, bytes, hasher)
    }

    fn write_asset_exclusive(
        &self,
        grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.store.write_asset_exclusive(grant, path, bytes, hasher)
    }

    fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
        self.store.watch(callbacks)
    }
}
