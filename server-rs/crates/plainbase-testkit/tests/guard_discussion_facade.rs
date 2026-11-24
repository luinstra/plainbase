//! Port of the `GuardedDiscussionFacadeTest.kt` cases that drive the guarded discussion facade over the real
//! discussion store, reads and writer of `DiscussionWorld`.

use std::error::Error;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use indexmap::IndexMap;
use plainbase_domain::discussion::{
    ApplicableUpdate, Comment, DiscussionId, DiscussionIndex, DiscussionRowData, DiscussionRows,
    DiscussionStore, EntryName, MAX_COMMENT_BYTES, RowUpdate, Upsert,
};
use plainbase_domain::kt::{Clock, SystemClock};
use plainbase_domain::principal::{Human, Principal, discussion_grant_for_tests};
use plainbase_domain::repository::{AuditEntry, AuditRepository, Role, RoleRepository, StoreError};
use plainbase_domain::root::{RootBackend, RootRegistry, RootStores};
use plainbase_domain::service::{
    AnchorMatches, DiscussionAction, DiscussionFacade, DiscussionFullReads, DiscussionPageResolver,
    DiscussionReads, DiscussionRefusal, DiscussionWriteOutcome, PolicyService,
    ProposalAuthorLabeler, ReliedOn, ServiceError,
};
use plainbase_fs::{LocalDiscussionStore, close_file};
use plainbase_guard::{
    DiscussionReadProjection, GuardedDiscussionFacade, GuardedDiscussionFacadePorts,
};
use plainbase_testkit::{DiscussionWorld, IndexHarness, IndexHarnessOptions, local_root};

type TestResult = Result<(), Box<dyn Error + Send + Sync>>;

/// Keeps every decision row in recording order.
#[derive(Default)]
struct Audits(Mutex<Vec<AuditEntry>>);

impl AuditRepository for Audits {
    fn record(&self, entry: AuditEntry) -> Result<(), StoreError> {
        self.0.lock().unwrap().push(entry);
        Ok(())
    }

    fn recent(&self, _: i32) -> Result<Vec<AuditEntry>, StoreError> {
        panic!("unexpected audit listing")
    }
}

/// The guarded facade over the world's root, discussion reads and real writer, behind a real enforced policy in
/// which the fixture's human holds `role`. The page resolver, absence classifier, index and projection come from a
/// real index fixture over the same root; no write here reaches them, and no page store is registered.
struct RealFixture {
    facade: GuardedDiscussionFacade,
    audits: Arc<Audits>,
    harness: IndexHarness,
}

impl RealFixture {
    /// `reads` defaults to reads wired exactly as the world's own.
    fn new(
        world: &DiscussionWorld,
        role: Role,
        reads: Option<Arc<DiscussionReads>>,
    ) -> Result<Self, Box<dyn Error + Send + Sync>> {
        let registry = Arc::new(RootRegistry::of(vec![local_root(
            DiscussionWorld::ROOT,
            &world.root_path,
            true,
        )?])?);
        let harness = IndexHarness::with_options(
            &world.root_path,
            IndexHarnessOptions {
                root_registry: Some(registry.clone()),
                availability: Some(world.availability.clone()),
                ..IndexHarnessOptions::default()
            },
        )?;
        harness
            .role_repository
            .upsert("builtin", "owner", role, SystemClock.now())?;
        let reads = reads.unwrap_or_else(|| {
            Arc::new(DiscussionReads::new(
                world.observed_rows().clone(),
                world.store.clone(),
                world.full_reads.clone(),
                world.sync.clone(),
                world.availability.clone(),
            ))
        });
        let audits = Arc::new(Audits::default());
        let (editable, object, enabled) = (registry.clone(), registry.clone(), registry.clone());
        let policy = PolicyService::new(
            harness.role_repository.clone(),
            harness.api_token_repository.clone(),
            audits.clone(),
            harness.identity_provider.clone(),
            Arc::new(SystemClock),
            true,
            move |root| {
                enabled
                    .by_name(root)
                    .is_some_and(|root| root.discussions_enabled)
            },
        )
        .with_editable_of(move |root| editable.by_name(root).is_some_and(|root| root.editable))
        .with_object_backend_of(move |root| {
            object
                .by_name(root)
                .is_some_and(|root| matches!(root.backend, RootBackend::Object { .. }))
        });
        let stores = Arc::new(RootStores::new(IndexMap::new()));
        let projection = DiscussionReadProjection::new(
            reads.clone(),
            Arc::new(DiscussionPageResolver::new(
                world.sync.clone(),
                world.availability.clone(),
                harness.absence.clone(),
            )),
            Arc::new(AnchorMatches::new(
                world.rows.clone(),
                world.store.clone(),
                world.full_reads.clone(),
                world.sync.clone(),
            )),
            harness.absence.clone(),
            stores.clone(),
        );
        let facade = GuardedDiscussionFacade::new(GuardedDiscussionFacadePorts {
            policy: Arc::new(policy),
            writer: Arc::new(world.writer(None)),
            reads,
            registry,
            availability: world.availability.clone(),
            resolver: harness.resolver.clone(),
            absence: harness.absence.clone(),
            index_builder: harness.builder.clone(),
            stores,
            labeler: Arc::new(ProposalAuthorLabeler::new(
                harness.api_token_repository.clone(),
                harness.user_repository.clone(),
            )),
            projection: Arc::new(projection),
        });
        Ok(Self {
            facade,
            audits,
            harness,
        })
    }

    fn audits(&self) -> Vec<AuditEntry> {
        self.audits.0.lock().unwrap().clone()
    }

    /// The only audit row, asserting there is exactly one.
    fn audit(&self) -> AuditEntry {
        let audits = self.audits();
        assert_eq!(audits.len(), 1, "{audits:?}");
        audits[0].clone()
    }

    fn close(self) -> Result<(), Box<dyn Error + Send + Sync>> {
        drop(self.facade);
        self.harness.close()
    }
}

fn human() -> Principal {
    Principal::Human(Human {
        issuer: "builtin".to_owned(),
        external_id: "owner".to_owned(),
    })
}

/// Starts a discussion on the world's guide page through its real writer.
fn start_discussion(world: &DiscussionWorld) -> Result<DiscussionId, Box<dyn Error + Send + Sync>> {
    let grant = discussion_grant_for_tests(
        world.root.clone(),
        DiscussionAction::Start,
        ReliedOn::default(),
    );
    Ok(world.start_discussion(&grant, None, None)?)
}

fn discussion_file(world: &DiscussionWorld, id: &DiscussionId, name: &EntryName) -> PathBuf {
    world.root_path.join(format!(
        ".plainbase/discussions/{}/{}",
        id.value(),
        name.file_name()
    ))
}

fn write_fixture_bytes(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    let written = file.write_all(bytes);
    let closed = close_file(file);
    written.and(closed)
}

fn refusal_of(outcome: Result<DiscussionWriteOutcome, ServiceError>) -> DiscussionRefusal {
    match outcome {
        Ok(DiscussionWriteOutcome::Refused(refusal)) => refusal,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn row_state(
    world: &DiscussionWorld,
    id: &DiscussionId,
) -> Result<Option<String>, Box<dyn Error + Send + Sync>> {
    Ok(world.rows.row(&world.root, id)?.map(|row| row.state))
}

#[test]
fn a_synced_malformed_marker_yields_an_audited_unreadable_refusal() -> TestResult {
    let world = DiscussionWorld::new()?;
    let discussion = start_discussion(&world)?;
    let marker = discussion_file(&world, &discussion, &EntryName::Marker);
    let malformed = [0xff];
    write_fixture_bytes(&marker, &malformed)?;
    world
        .index
        .publish(&world.root, &discussion, true, &mut || {
            world.store.read(&world.root, &discussion, None)
        })?;
    assert_eq!(
        row_state(&world, &discussion)?.as_deref(),
        Some("unreadable")
    );
    let fixture = RealFixture::new(&world, Role::Viewer, None)?;

    let refusal = refusal_of(fixture.facade.comment(
        &human(),
        &discussion,
        Some(&world.root),
        "reply",
    ));
    assert_eq!(
        (refusal.status, refusal.code.as_str()),
        (409, "discussion_unreadable")
    );
    let audit = fixture.audit();
    assert_eq!(
        audit.resource,
        format!(
            "{}:discussion/{}/comment",
            DiscussionWorld::ROOT,
            discussion.value()
        )
    );
    assert_eq!(audit.decision, "allowed");
    assert_eq!(fs::read(&marker)?, malformed);
    fixture.close()?;
    world.close()
}

#[test]
fn an_unsynced_malformed_or_oversized_comment_can_be_purged_through_the_real_store() -> TestResult {
    let cases = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/guard_discussion_facade/corrupt_comments.tsv"
    ));
    let mut count = 0;
    for case in cases.lines() {
        let corrupt = match case {
            "malformed" => vec![0xff],
            "oversized" => vec![b'A'; MAX_COMMENT_BYTES + 1],
            other => panic!("unknown corruption {other}"),
        };
        let world = DiscussionWorld::new()?;
        let discussion = start_discussion(&world)?;
        // The first comment id the world mints: the starting comment.
        let comment_id = DiscussionWorld::comment_id(101)?;
        let target = discussion_file(
            &world,
            &discussion,
            &EntryName::Comment(Comment {
                id: comment_id.clone(),
            }),
        );
        write_fixture_bytes(&target, &corrupt)?;
        world.sync.enter(&world.root, "force file facts")?;
        let fixture = RealFixture::new(&world, Role::Admin, None)?;

        let refusal = refusal_of(fixture.facade.edit(
            &human(),
            &discussion,
            Some(&world.root),
            &comment_id,
            "changed",
        ));
        assert_eq!(
            (refusal.status, refusal.code.as_str()),
            (409, "discussion_unreadable")
        );
        assert_eq!(fs::read(&target)?, corrupt);

        let purged = fixture
            .facade
            .purge(&human(), &discussion, Some(&world.root), &comment_id);
        assert!(
            matches!(purged, Ok(DiscussionWriteOutcome::Done { .. })),
            "{purged:?}"
        );
        assert!(!target.try_exists()?);
        let decisions: Vec<(String, String)> = fixture
            .audits()
            .into_iter()
            .map(|audit| (audit.action, audit.decision))
            .collect();
        assert_eq!(
            decisions,
            [
                ("DISCUSS".to_owned(), "allowed".to_owned()),
                ("PURGE".to_owned(), "allowed".to_owned())
            ]
        );
        fixture.close()?;
        world.close()?;
        count += 1;
    }
    assert_eq!(count, 2);
    Ok(())
}

#[test]
fn synced_failed_row_and_unsynced_marker_i_o_failure_return_503() -> TestResult {
    let world = DiscussionWorld::new()?;
    let discussion = start_discussion(&world)?;
    let marker = discussion_file(&world, &discussion, &EntryName::Marker);
    let before = fs::read(&marker)?;
    let failing_store: Arc<dyn DiscussionStore> = Arc::new(
        LocalDiscussionStore::new(IndexMap::from([(
            world.root.clone(),
            world.root_path.clone(),
        )]))?
        .with_read_entry_bytes(|path, _| {
            if path
                .file_name()
                .is_some_and(|name| *name == *EntryName::Marker.file_name())
            {
                return Err(io::Error::other("fixture marker read failed"));
            }
            fs::read(path)
        }),
    );
    let failed = RowUpdate::Upsert(Box::new(Upsert {
        row: DiscussionRowData::new("failed"),
        entries: Vec::new(),
    }));
    let failed = ApplicableUpdate::try_from(&failed)?;
    let rows: &dyn DiscussionRows = world.rows.as_ref();
    rows.writing(|writer| writer.apply(&world.root, &discussion, failed, None, false))?;
    assert_eq!(row_state(&world, &discussion)?.as_deref(), Some("failed"));
    let synced = RealFixture::new(&world, Role::Viewer, None)?;

    let rooted = refusal_of(synced.facade.comment(
        &human(),
        &discussion,
        Some(&world.root),
        "reply",
    ));
    assert_eq!(
        (rooted.status, rooted.code.as_str()),
        (503, "content_unreadable")
    );
    assert_eq!(
        synced.audit().resource,
        format!(
            "{}:discussion/{}/comment",
            DiscussionWorld::ROOT,
            discussion.value()
        )
    );

    world.sync.enter(&world.root, "force file facts")?;
    let fallback_reads = Arc::new(DiscussionReads::new(
        world.rows.clone(),
        failing_store.clone(),
        Arc::new(DiscussionFullReads::new(failing_store)),
        world.sync.clone(),
        world.availability.clone(),
    ));
    let unsynced = RealFixture::new(&world, Role::Viewer, Some(fallback_reads))?;
    let bare = refusal_of(unsynced.facade.comment(
        &human(),
        &discussion,
        Some(&world.root),
        "reply",
    ));
    assert_eq!(
        (bare.status, bare.code.as_str()),
        (503, "content_unreadable")
    );
    assert_eq!(
        unsynced.audit().resource,
        format!("discussion/{}/comment", discussion.value())
    );
    assert_eq!(fs::read(&marker)?, before);
    synced.close()?;
    unsynced.close()?;
    world.close()
}
