//! Ports DiscussionPageSupplierCacheTest and DiscussionWireGoldenTest over the real discussion store.

pub mod support;

use std::fs::{self, File};
use std::io::{self, Write};
use std::ops::ControlFlow;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::{
    content::{
        CasResult, ContentEntry, ContentPathPolicy, ContentStat, ContentStore, CreateResult,
        ScanResult, StoreRead, TreePath, WatchCallbacks, WatchHandle,
    },
    discussion::{
        Ambiguous, Anchor, AnchorMatch, AnchorSelection, ApplicableUpdate, BootTombstone,
        COLLECTION_DIR, CollectionVisit, Comment, Decoded, DiscussionCodec, DiscussionId,
        DiscussionIndex, DiscussionPersistenceFailure, DiscussionRecord, DiscussionRowData,
        DiscussionRows, DiscussionStore, EntriesRead, EntryListing, EntryName, EntryPath, EntryPut,
        EntryVersion, IdentityDigest, MatchRange, PageRef, Placement, Quote, QuoteCapture,
        RESERVED_COLLECTION_ROOT, RowUpdate, Stamp, StoreWrite, Tombstone, Upsert,
    },
    page::{Frontmatter, IndexedPage, PageId, PageIndex, RootSection},
    principal::{DiscussionGrant, EditGrant},
    repository::{BindOutcome, IdMapRepository, Supersession},
    root::{RootName, RootStoreEntry, RootStores, RootedPath},
    service::{
        AbsenceClassifier, AnchorMatches, CitationFactory, DiscussionAction, DiscussionFullReads,
        DiscussionPageResolver, DiscussionReads, ReliedOn, RootStoreError, ServiceError,
    },
};
use plainbase_fs::{LocalContentStore, LocalDiscussionStore, close_file};
use plainbase_guard::DiscussionReadProjection;
use plainbase_protocol::{DiscussionItemDto, DiscussionListDto};
use plainbase_store::sqldelight::{DatabaseFactory, SqlDelightIdMapRepository};
use plainbase_testkit::DiscussionWorld;
use serde_json::{Value, json};
use support::discussion_grant_for_tests;
use time::OffsetDateTime;

const LIST_GOLDEN: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../server/src/test/resources/golden/rest/discussion-list-page.json"
));
const DETAIL_GOLDEN: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../server/src/test/resources/golden/rest/discussion-detail-page.json"
));

#[test]
fn should_reload_an_evicted_page_and_cache_a_match_under_its_fresh_byte_hash() {
    let world = DiscussionWorld::new().unwrap();
    let pages = [&world.page, &world.page, &world.other_page, &world.page];
    let ids = pages.map(|page| start_quoted(&world, page));
    let first = write_page(&world, &world.page);
    write_page(&world, &world.other_page);
    let revised = b"# Discussion page\n\nA changed page body.\n";
    let other = world.other_page.path.clone();
    let content = Arc::new(CountedContent::new(&world, move |path| {
        if *path == other {
            write_bytes(&first, revised)?;
        }
        Ok(())
    }));
    let snapshot = snapshot(&world, [&world.page, &world.other_page]);

    let listed = projector(&world, Some(content.clone()))
        .root_list(&world.root, &snapshot, None, 50, None)
        .unwrap();

    assert_ids(&listed, &ids);
    assert_eq!(listed.discussions.last().unwrap().state, "changed");
    assert_eq!(
        content.calls.lock().unwrap().iter().collect::<Vec<_>>(),
        [&world.page.path, &world.other_page.path, &world.page.path]
    );
    let cached = world.rows.cached(&world.root, &ids[3]).unwrap().unwrap();
    assert_eq!(cached.page_hash, CitationFactory.content_hash(revised));
    world.close().unwrap();
}

#[test]
fn should_keep_the_loaded_page_when_an_intervening_quote_uses_a_persistent_match() {
    let world = DiscussionWorld::new().unwrap();
    let ids = [&world.page, &world.other_page, &world.page].map(|page| start_quoted(&world, page));
    write_page(&world, &world.page);
    write_page(&world, &world.other_page);
    let snapshot = snapshot(&world, [&world.page, &world.other_page]);
    let other = &snapshot.pages()[1];
    let row = world.rows.row(&world.root, &ids[1]).unwrap().unwrap();
    world
        .observed_rows()
        .writing(|writer| {
            writer.store_match(
                &world.root,
                &ids[1],
                row.anchor_hash.as_deref().unwrap(),
                &other.content_hash,
                &AnchorMatch::Exact { range: range(0, 1) },
            )
        })
        .unwrap();
    let content = Arc::new(CountedContent::new(&world, |_| Ok(())));

    let listed = projector(&world, Some(content.clone()))
        .root_list(&world.root, &snapshot, None, 50, None)
        .unwrap();

    assert_ids(&listed, &ids);
    assert_eq!(states(&listed), ["exact", "exact", "exact"]);
    assert_eq!(
        content.calls.lock().unwrap().as_slice(),
        std::slice::from_ref(&world.page.path)
    );
    world.close().unwrap();
}

#[test]
fn should_propagate_a_replacement_read_failure() {
    let world = DiscussionWorld::new().unwrap();
    for page in [&world.page, &world.other_page] {
        start_quoted(&world, page);
    }
    write_page(&world, &world.page);
    write_page(&world, &world.other_page);
    let other = world.other_page.path.clone();
    let failure = Arc::new(io::Error::other("replacement page unavailable"));
    let injected = failure.clone();
    let content = Arc::new(CountedContent::new(&world, move |path| {
        if *path == other {
            return Err(io::Error::other(injected.clone()));
        }
        Ok(())
    }));
    let snapshot = snapshot(&world, [&world.page, &world.other_page]);

    let error = projector(&world, Some(content.clone()))
        .root_list(&world.root, &snapshot, None, 50, None)
        .unwrap_err();

    let ServiceError::Internal(cause) = error else {
        panic!("expected the page read error, got {error:?}");
    };
    let returned = cause.downcast_ref::<io::Error>().unwrap();
    assert_eq!(returned.to_string(), "replacement page unavailable");
    let source = returned
        .get_ref()
        .unwrap()
        .downcast_ref::<Arc<io::Error>>()
        .unwrap();
    assert!(Arc::ptr_eq(source, &failure));
    assert_eq!(
        content.calls.lock().unwrap().iter().collect::<Vec<_>>(),
        [&world.page.path, &world.other_page.path]
    );
    world.close().unwrap();
}

#[test]
fn page_level_list_and_detail_preserve_null_wire_fields_and_raw_markdown_safety()
-> Result<(), plainbase_domain::discussion::IdentityDigestError> {
    let world = DiscussionWorld::new().unwrap();
    let markdown = "<script>alert(1)</script>\n\n[guide](../other.md)\n";
    let id = world
        .start_discussion(&start_grant(&world), Some(markdown), None)
        .unwrap();
    let linked = PageRef {
        page_id: world.other_page.page_id,
        path: TreePath::require("other.md").unwrap(),
    };
    let snapshot = snapshot(&world, [&world.page, &linked]);
    let projection = projector(&world, None);
    let listed = projection
        .page_list(&world.root, &snapshot.pages()[0], &snapshot, None, 7)
        .unwrap();

    let key = IdentityDigest::of(&world.actor.actor.subject)?;
    let mut expected: Value = serde_json::from_str(LIST_GOLDEN).unwrap();
    assert_eq!(expected["discussions"].as_array().unwrap().len(), 1);
    // The shared wire fixture uses a different page, author and clock.
    let item = &mut expected["discussions"][0];
    item["id"] = json!(id.value());
    item["page"]["id"] = json!(world.page.page_id.value());
    item["page"]["path"] = json!(world.page.path.value());
    item["starter"]["key"] = json!(key);
    item["starter"]["kind"] = json!("human");
    item["starter"]["label"] = json!("World writer");
    item["created"] = json!("2026-09-26T10:00:00.000Z");
    item["updated"] = json!("2026-09-26T10:00:00.000Z");
    assert_eq!(serde_json::to_value(listed).unwrap(), expected);

    let detail = projection
        .detail(&world.root, &id, &snapshot, None, 1)
        .unwrap();
    let [comment] = detail.comments.as_slice() else {
        panic!("expected one comment, got {:?}", detail.comments);
    };
    assert_eq!(comment.markdown, markdown);
    assert!(!comment.html.contains("<script>"));
    assert!(comment.html.contains("&lt;script&gt;"));
    assert!(comment.html.contains("href=\"/docs/other.md\""));
    let mut expected_detail: Value = serde_json::from_str(DETAIL_GOLDEN).unwrap();
    let anchor = &mut expected_detail["discussion"]["anchor"];
    anchor["content_hash"] = json!(world.page_anchor.content_hash());
    assert_eq!(detail.discussion.unwrap().get("anchor"), Some(&*anchor));
    world.close().unwrap();
    Ok(())
}

#[test]
fn quote_matching_reads_a_page_once_on_miss_and_zero_times_on_cache_hit() {
    let world = DiscussionWorld::new().unwrap();
    start_quoted(&world, &world.page);
    start_quoted(&world, &world.page);
    write_page(&world, &world.page);
    let content = Arc::new(CountedContent::new(&world, |_| Ok(())));
    let projection = projector(&world, Some(content.clone()));
    let snapshot = snapshot(&world, [&world.page]);
    let page = &snapshot.pages()[0];

    let missed = projection
        .page_list(&world.root, page, &snapshot, None, 2)
        .unwrap();
    assert_eq!(states(&missed), ["exact", "exact"]);
    assert_eq!(content.calls.lock().unwrap().len(), 1);

    let cached = projection
        .page_list(&world.root, page, &snapshot, None, 2)
        .unwrap();
    assert_eq!(states(&cached), ["exact", "exact"]);
    assert_eq!(
        content.calls.lock().unwrap().len(),
        1,
        "the persistent matches must serve the second request without another page read"
    );
    world.close().unwrap();
}

#[test]
fn incomplete_and_failed_rows_retain_required_null_fields_in_root_listing() {
    let world = DiscussionWorld::new().unwrap();
    let incomplete = DiscussionWorld::discussion_id(10).unwrap();
    let failed = DiscussionWorld::discussion_id(11).unwrap();
    upsert(
        &world,
        &incomplete,
        DiscussionRowData {
            comment_count: 3,
            ..DiscussionRowData::new("incomplete")
        },
        None,
    );
    upsert(
        &world,
        &failed,
        DiscussionRowData {
            comment_count: 2,
            ..page_row(&world.page)
        },
        None,
    );
    let update = RowUpdate::Failed {
        reason: "Access denied: /private/content/discussion.md".into(),
    };
    world
        .observed_rows()
        .writing(|writer| {
            writer.apply(
                &world.root,
                &failed,
                (&update).try_into().unwrap(),
                None,
                false,
            )
        })
        .unwrap();
    let snapshot = PageIndex::empty();
    let projection = projector(&world, None);

    let listed = projection
        .root_list(&world.root, &snapshot, None, 50, None)
        .unwrap();
    assert_eq!(states(&listed), ["incomplete", "unreadable"]);
    let first = &listed.discussions[0];
    assert_eq!(first.page.id, None);
    assert_eq!(first.page.path, None);
    assert_eq!(first.page.resolution, "unknown");
    assert_eq!(first.comment_count, 3);
    assert_eq!(first.reason, None);
    let second = &listed.discussions[1];
    assert_eq!(second.page.id, Some(world.page.page_id.value()));
    assert_eq!(second.reason.as_deref(), Some("read_failure"));
    assert_eq!(second.status, None);
    assert_eq!(second.starter, None);
    let filtered = projection
        .root_list(&world.root, &snapshot, None, 50, Some("unreadable"))
        .unwrap();
    let detail = projection
        .detail(&world.root, &failed, &snapshot, None, 7)
        .unwrap();
    assert_ids(&filtered, &[failed]);
    assert!(detail.comments.is_empty());
    assert_eq!(detail.discussion.unwrap().get("anchor"), Some(&Value::Null));
    world.close().unwrap();
}

#[test]
fn actual_failed_reparse_and_degraded_file_failure_expose_one_stable_wire_reason() {
    let world = DiscussionWorld::new().unwrap();
    let id = world
        .start_discussion(&start_grant(&world), None, None)
        .unwrap();
    let marker = discussion_path(&world, &id).join(EntryName::Marker.file_name());
    let failing = Arc::new(FailedFullRead {
        local: world.store.clone(),
        id: id.clone(),
        cause: format!("Access denied: {}", marker.display()),
    });
    world
        .reparser(Some(failing.clone()))
        .settle(&world.root, &id)
        .unwrap();
    let persisted = world.rows.row(&world.root, &id).unwrap().unwrap();
    assert!(persisted.reason.unwrap().contains(marker.to_str().unwrap()));
    let snapshot = PageIndex::empty();
    let indexed = projector(&world, None);

    let listed = indexed
        .root_list(&world.root, &snapshot, None, 50, None)
        .unwrap();
    assert_eq!(only_item(&listed).reason.as_deref(), Some("read_failure"));
    let detail = indexed
        .detail(&world.root, &id, &snapshot, None, 1)
        .unwrap();
    assert_eq!(
        detail.discussion.unwrap().get("reason"),
        Some(&json!("read_failure"))
    );

    world
        .sync
        .enter(&world.root, "force file fallback")
        .unwrap();
    let full_reads = Arc::new(DiscussionFullReads::new(failing.clone()));
    let degraded = projection_with(
        &world,
        discussion_reads(&world, failing.clone(), full_reads),
        id_map(),
        None,
    );
    let listed = degraded
        .root_list(&world.root, &snapshot, None, 50, None)
        .unwrap();
    assert_eq!(only_item(&listed).reason.as_deref(), Some("read_failure"));
    world.close().unwrap();
}

#[test]
fn matching_states_project_bounded_ranges_candidates_placement_and_nulls() {
    let world = DiscussionWorld::new().unwrap();
    let snapshot = snapshot(&world, [&world.page]);
    let page = &snapshot.pages()[0];
    let hash = format!("sha256:{}", "a".repeat(64));
    let matches = [
        AnchorMatch::Exact { range: range(1, 3) },
        AnchorMatch::Moved { range: range(5, 7) },
        AnchorMatch::Ambiguous(Ambiguous {
            count: 2,
            candidates: vec![range(9, 11), range(13, 15)],
            truncated: false,
        }),
        AnchorMatch::Changed {
            placement: Placement::Line { line: 12 },
        },
    ];
    for (number, matched) in (20..24).zip(&matches) {
        let id = DiscussionWorld::discussion_id(number).unwrap();
        upsert(
            &world,
            &id,
            DiscussionRowData {
                status: Some("open".into()),
                anchor_kind: Some("quote".into()),
                anchor_hash: Some(hash.clone()),
                starter_key: Some("digest".into()),
                starter_kind: Some("agent".into()),
                starter_label: Some("Agent".into()),
                quote_preview: Some("quoted".into()),
                ..page_row(&world.page)
            },
            Some((&hash, &page.content_hash, matched)),
        );
    }
    let projection = projector(&world, None);

    let listed = projection
        .page_list(&world.root, page, &snapshot, None, 7)
        .unwrap();
    assert_eq!(states(&listed), ["exact", "moved", "ambiguous", "changed"]);
    let items = &listed.discussions;
    assert_eq!(items[0].range.as_ref().unwrap().byte_start, 1);
    assert_eq!(items[1].range.as_ref().unwrap().byte_end, 7);
    assert_eq!(items[2].range, None);
    let starts: Vec<_> = items[2]
        .candidates
        .as_ref()
        .unwrap()
        .items
        .iter()
        .map(|range| range.byte_start)
        .collect();
    assert_eq!(starts, [9, 13]);
    let placement = items[3].placement.as_ref().unwrap();
    assert_eq!(placement.kind, "line");
    assert_eq!(placement.line, Some(12));
    assert_eq!(items[3].candidates, None);
    let ambiguous = projection
        .root_list(&world.root, &snapshot, None, 50, Some("ambiguous"))
        .unwrap();
    assert_ids(&ambiguous, &[DiscussionWorld::discussion_id(22).unwrap()]);
    world.close().unwrap();
}

#[test]
fn missing_anchor_matches_from_absent_and_incomplete_markers_use_a_truthful_public_reason() {
    let world = DiscussionWorld::new().unwrap();
    let absent = DiscussionWorld::discussion_id(40).unwrap();
    let incomplete = DiscussionWorld::discussion_id(41).unwrap();
    let folder = discussion_path(&world, &incomplete);
    fs::create_dir_all(&folder).unwrap();
    let comment = EntryName::Comment(Comment {
        id: DiscussionWorld::comment_id(901).unwrap(),
    });
    write_bytes(&folder.join(comment.file_name()), b"\xff").unwrap();
    for id in [&absent, &incomplete] {
        upsert(
            &world,
            id,
            DiscussionRowData {
                status: Some("open".into()),
                anchor_kind: Some("quote".into()),
                anchor_hash: Some(format!("sha256:{}", "a".repeat(64))),
                ..page_row(&world.page)
            },
            None,
        );
    }
    write_page(&world, &world.page);
    let content = LocalContentStore::new(world.root_path.clone()).unwrap();
    content.scan().unwrap();
    let snapshot = snapshot(&world, [&world.page]);

    let listed = projector(&world, Some(Arc::new(content)))
        .root_list(&world.root, &snapshot, None, 50, None)
        .unwrap();

    assert_ids(&listed, &[absent, incomplete]);
    assert_eq!(states(&listed), ["unreadable", "unreadable"]);
    let reasons: Vec<_> = listed
        .discussions
        .iter()
        .map(|item| item.reason.as_deref())
        .collect();
    assert_eq!(
        reasons,
        [Some("anchor_unavailable"), Some("anchor_unavailable")]
    );
    world.close().unwrap();
}

#[test]
fn orphaned_and_unavailable_rows_keep_page_identity_without_a_live_range() {
    let world = DiscussionWorld::new().unwrap();
    let orphan = DiscussionWorld::discussion_id(30).unwrap();
    let unavailable = DiscussionWorld::discussion_id(31).unwrap();
    for (id, page, status, comment_count) in [
        (&orphan, &world.page, "open", 1),
        (&unavailable, &world.other_page, "resolved", 2),
    ] {
        upsert(
            &world,
            id,
            DiscussionRowData {
                status: Some(status.into()),
                anchor_kind: Some("page".into()),
                comment_count,
                ..page_row(page)
            },
            None,
        );
    }
    let id_map = id_map();
    // A third ID keeps the second discussion's recorded path in limbo while both recorded IDs are absent.
    assert_eq!(
        id_map
            .bind(
                &RootedPath {
                    root: world.root.clone(),
                    path: world.other_page.path.clone()
                },
                PageId::require("01900000-0000-4000-8000-000000000003").unwrap(),
                true,
                &Supersession::none(),
            )
            .unwrap(),
        BindOutcome::Bound
    );
    let projection = projection_with(
        &world,
        discussion_reads(&world, world.store.clone(), world.full_reads.clone()),
        id_map,
        None,
    );

    let listed = projection
        .root_list(&world.root, &PageIndex::empty(), None, 50, None)
        .unwrap();

    assert_eq!(states(&listed), ["orphaned", "unavailable"]);
    let items = &listed.discussions;
    assert_eq!(
        items
            .iter()
            .map(|item| item.page.resolution.as_str())
            .collect::<Vec<_>>(),
        ["orphaned", "unavailable"]
    );
    assert_eq!(
        items
            .iter()
            .map(|item| item.page.id.as_deref())
            .collect::<Vec<_>>(),
        [
            Some(world.page.page_id.value().as_str()),
            Some(world.other_page.page_id.value().as_str()),
        ]
    );
    assert_eq!(
        items
            .iter()
            .map(|item| item.range.as_ref())
            .collect::<Vec<_>>(),
        [None, None]
    );
    assert_eq!(
        items
            .iter()
            .map(|item| item.status.as_deref())
            .collect::<Vec<_>>(),
        [Some("open"), Some("resolved")]
    );
    world.close().unwrap();
}

#[test]
fn fresh_unselected_symlink_masks_a_synced_ok_detail_row() {
    let world = DiscussionWorld::new().unwrap();
    let id = world
        .start_discussion(&start_grant(&world), None, None)
        .unwrap();
    let folder = discussion_path(&world, &id);
    let comment = EntryName::Comment(Comment {
        id: DiscussionWorld::comment_id(999).unwrap(),
    });
    symlink(folder.join("absent.md"), folder.join(comment.file_name())).unwrap();
    let snapshot = snapshot(&world, [&world.page]);

    let detail = projector(&world, None)
        .detail(&world.root, &id, &snapshot, None, 1)
        .unwrap();

    assert!(detail.comments.is_empty());
    let item = detail.discussion.unwrap();
    assert_eq!(item.get("state"), Some(&json!("unreadable")));
    assert_eq!(item.get("status"), Some(&Value::Null));
    assert_eq!(item.get("anchor"), Some(&Value::Null));
    world.close().unwrap();
}

fn start_grant(world: &DiscussionWorld) -> DiscussionGrant {
    discussion_grant_for_tests(
        world.root.clone(),
        DiscussionAction::Start,
        ReliedOn::default(),
    )
}

fn start_quoted(world: &DiscussionWorld, page: &PageRef) -> DiscussionId {
    let id = world
        .start_discussion_on(
            &start_grant(world),
            page,
            &world.page_anchor,
            "First comment from the real writer.\n",
            None,
        )
        .unwrap();
    // The fixture's ASCII source gives the same byte and UTF-16 offset for this quote.
    let start = std::str::from_utf8(&world.page_bytes)
        .unwrap()
        .find("stable")
        .unwrap();
    let capture = QuoteCapture::at(
        &world.page_bytes,
        start,
        start + 6,
        &[],
        AnchorSelection::Narrowed,
    )
    .unwrap();
    let only = IndexSet::from([EntryName::Marker]);
    let EntriesRead::Present { mut entries, .. } =
        world.store.read(&world.root, &id, Some(&only)).unwrap()
    else {
        panic!("started discussion has no marker");
    };
    assert_eq!(entries.len(), 1);
    let raw = &mut entries[0];
    let Decoded::Ok(marker) = DiscussionCodec::decode_discussion(&raw.take().unwrap()) else {
        panic!("started discussion has an unreadable marker");
    };
    let mut fields = marker.fields().clone();
    fields.anchor = Anchor::Quote(Quote {
        content_hash: world.page_anchor.content_hash().to_owned(),
        commit: None,
        capture,
    });
    let record = DiscussionRecord::new(fields).unwrap();
    let entry = EntryPath {
        id: id.clone(),
        name: EntryName::Marker,
    };
    assert!(matches!(
        world
            .store
            .replace(
                &world.root,
                &entry,
                &raw.version,
                &DiscussionCodec::encode_discussion(&record).unwrap()
            )
            .unwrap(),
        StoreWrite::Written(_)
    ));
    world
        .index
        .publish(&world.root, &id, true, &mut || {
            world.store.read(&world.root, &id, None)
        })
        .unwrap();
    id
}

fn write_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    let written = file.write_all(bytes);
    let closed = close_file(file);
    written.and(closed)
}

fn write_page(world: &DiscussionWorld, page: &PageRef) -> PathBuf {
    let file = world.root_path.join(page.path.value());
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    write_bytes(&file, &world.page_bytes).unwrap();
    file
}

fn discussion_path(world: &DiscussionWorld, id: &DiscussionId) -> PathBuf {
    world
        .root_path
        .join(RESERVED_COLLECTION_ROOT)
        .join(COLLECTION_DIR)
        .join(id.value())
}

fn snapshot<'a>(
    world: &DiscussionWorld,
    pages: impl IntoIterator<Item = &'a PageRef>,
) -> PageIndex {
    let pages = pages
        .into_iter()
        .map(|page| {
            Arc::new(IndexedPage {
                id: page.page_id,
                root: world.root.clone(),
                path: page.path.clone(),
                slug: "discussion".into(),
                url_path: Some(page.path.clone()),
                title: "Discussion page".into(),
                frontmatter: Frontmatter::empty(),
                materialized: true,
                markdown: std::str::from_utf8(&world.page_bytes).unwrap().to_owned(),
                content_hash: CitationFactory.content_hash(&world.page_bytes),
                commit: None,
                html: String::new(),
                headings: Vec::new(),
                links: Vec::new(),
                sections: Vec::new(),
            })
        })
        .collect();
    PageIndex::new(vec![RootSection {
        root: world.root.clone(),
        pages,
        folders: Vec::new(),
        assets: IndexSet::new(),
    }])
    .unwrap()
}

fn projector(
    world: &DiscussionWorld,
    store: Option<Arc<dyn ContentStore>>,
) -> DiscussionReadProjection {
    projection_with(
        world,
        discussion_reads(world, world.store.clone(), world.full_reads.clone()),
        id_map(),
        store,
    )
}

fn id_map() -> Arc<SqlDelightIdMapRepository> {
    Arc::new(SqlDelightIdMapRepository::new(Arc::new(
        DatabaseFactory::create_in_memory_driver().unwrap(),
    )))
}

fn discussion_reads(
    world: &DiscussionWorld,
    store: Arc<dyn DiscussionStore>,
    full_reads: Arc<DiscussionFullReads>,
) -> Arc<DiscussionReads> {
    Arc::new(DiscussionReads::new(
        world.observed_rows().clone(),
        store,
        full_reads,
        world.sync.clone(),
        world.availability.clone(),
    ))
}

fn projection_with(
    world: &DiscussionWorld,
    reads: Arc<DiscussionReads>,
    id_map: Arc<SqlDelightIdMapRepository>,
    store: Option<Arc<dyn ContentStore>>,
) -> DiscussionReadProjection {
    let absence = Arc::new(AbsenceClassifier::new(
        id_map,
        IndexMap::from([(world.root.clone(), ContentPathPolicy::all())]),
    ));
    let resolver = Arc::new(DiscussionPageResolver::new(
        world.sync.clone(),
        world.availability.clone(),
        absence.clone(),
    ));
    let matches = Arc::new(AnchorMatches::new(
        world.rows.clone(),
        world.store.clone(),
        world.full_reads.clone(),
        world.sync.clone(),
    ));
    // An empty registry makes any unexpected page lookup fail the successful projection.
    let stores = store
        .into_iter()
        .map(|store| {
            (
                world.root.clone(),
                RootStoreEntry {
                    store,
                    manifests: None,
                },
            )
        })
        .collect();
    DiscussionReadProjection::new(
        reads,
        resolver,
        matches,
        absence,
        Arc::new(RootStores::new(stores)),
    )
}

fn page_row(page: &PageRef) -> DiscussionRowData {
    DiscussionRowData {
        page_id: Some(page.page_id),
        page_path: Some(page.path.clone()),
        ..DiscussionRowData::new("ok")
    }
}

fn upsert(
    world: &DiscussionWorld,
    id: &DiscussionId,
    row: DiscussionRowData,
    cached: Option<(&str, &str, &AnchorMatch)>,
) {
    let update = RowUpdate::Upsert(Box::new(Upsert {
        row,
        entries: Vec::new(),
    }));
    world
        .observed_rows()
        .writing(|writer| {
            writer.apply(
                &world.root,
                id,
                ApplicableUpdate::try_from(&update).unwrap(),
                None,
                false,
            )?;
            if let Some((anchor_hash, page_hash, matched)) = cached {
                writer.store_match(&world.root, id, anchor_hash, page_hash, matched)?;
            }
            Ok::<(), DiscussionPersistenceFailure>(())
        })
        .unwrap();
}

fn range(byte_start: usize, byte_end: usize) -> MatchRange {
    MatchRange {
        byte_start,
        byte_end,
    }
}

fn assert_ids(list: &DiscussionListDto, ids: &[DiscussionId]) {
    let actual: Vec<_> = list
        .discussions
        .iter()
        .map(|item| item.id.as_str())
        .collect();
    let expected: Vec<_> = ids.iter().map(DiscussionId::value).collect();
    assert_eq!(actual, expected);
}

fn states(list: &DiscussionListDto) -> Vec<&str> {
    list.discussions
        .iter()
        .map(|item| item.state.as_str())
        .collect()
}

fn only_item(list: &DiscussionListDto) -> &DiscussionItemDto {
    let [item] = list.discussions.as_slice() else {
        panic!("expected one item, got {:?}", list.discussions);
    };
    item
}

struct CountedContent<F> {
    local: LocalContentStore,
    calls: Mutex<Vec<TreePath>>,
    before_classified_read: F,
}

impl<F: Fn(&TreePath) -> io::Result<()>> CountedContent<F> {
    fn new(world: &DiscussionWorld, before_classified_read: F) -> Self {
        let local = LocalContentStore::new(world.root_path.clone()).unwrap();
        local.scan().unwrap();
        Self {
            local,
            calls: Mutex::new(Vec::new()),
            before_classified_read,
        }
    }
}

impl<F: Fn(&TreePath) -> io::Result<()> + Send + Sync> ContentStore for CountedContent<F> {
    fn available(&self) -> Result<bool, RootStoreError> {
        self.local.available()
    }

    fn scan(&self) -> Result<ScanResult, RootStoreError> {
        self.local.scan()
    }

    fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.local.read(path)
    }

    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        self.calls.lock().unwrap().push(path.clone());
        (self.before_classified_read)(path).map_err(RootStoreError::Io)?;
        self.local.read_classified(path)
    }

    fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        self.local.list(dir)
    }

    fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        self.local.stat(path)
    }

    fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        self.local.write(path, bytes)
    }

    fn compare_and_swap_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError> {
        self.local
            .compare_and_swap_write(path, base_hash, bytes, hasher)
    }

    fn create_exclusive(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.local.create_exclusive(path, bytes, hasher)
    }

    fn write_asset_exclusive(
        &self,
        grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        ContentStore::write_asset_exclusive(&self.local, grant, path, bytes, hasher)
    }

    fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
        self.local.watch(callbacks)
    }
}

struct FailedFullRead {
    local: Arc<LocalDiscussionStore>,
    id: DiscussionId,
    cause: String,
}

impl DiscussionStore for FailedFullRead {
    fn visit(
        &self,
        root: &RootName,
        visitor: &mut dyn FnMut(&DiscussionId, bool) -> io::Result<ControlFlow<()>>,
    ) -> Result<CollectionVisit, RootStoreError> {
        self.local.visit(root, visitor)
    }

    fn stamp(&self, root: &RootName, id: &DiscussionId) -> Result<Option<Stamp>, RootStoreError> {
        self.local.stamp(root, id)
    }

    fn sweep_boot_residue(
        &self,
        root: &RootName,
        now: OffsetDateTime,
        min_age: Duration,
    ) -> Result<Vec<BootTombstone>, RootStoreError> {
        self.local.sweep_boot_residue(root, now, min_age)
    }

    fn tombstone_bytes(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.local.tombstone_bytes(root, tombstone)
    }

    fn read(
        &self,
        root: &RootName,
        id: &DiscussionId,
        only: Option<&IndexSet<EntryName>>,
    ) -> Result<EntriesRead, RootStoreError> {
        if id == &self.id && only.is_none() {
            return Err(RootStoreError::Io(io::Error::other(self.cause.clone())));
        }
        self.local.read(root, id, only)
    }

    fn list_entries(
        &self,
        root: &RootName,
        id: &DiscussionId,
    ) -> Result<EntryListing, RootStoreError> {
        self.local.list_entries(root, id)
    }

    fn read_known_entry(
        &self,
        root: &RootName,
        id: &DiscussionId,
        name: &EntryName,
    ) -> Result<EntriesRead, RootStoreError> {
        self.local.read_known_entry(root, id, name)
    }

    fn create_files(
        &self,
        root: &RootName,
        id: &DiscussionId,
        puts: Vec<EntryPut>,
    ) -> Result<StoreWrite, RootStoreError> {
        DiscussionStore::create_files(self.local.as_ref(), root, id, puts)
    }

    fn replace(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
        bytes: &[u8],
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.replace(root, entry, version, bytes)
    }

    fn purge(
        &self,
        root: &RootName,
        entry: &EntryPath,
        version: &EntryVersion,
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.purge(root, entry, version)
    }

    fn restore(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.restore(root, tombstone)
    }

    fn discard(
        &self,
        root: &RootName,
        tombstone: &Tombstone,
    ) -> Result<StoreWrite, RootStoreError> {
        self.local.discard(root, tombstone)
    }
}
