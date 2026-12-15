//! Guarded writes and rescans enforce roles, audit denials and preserve proposal-application origin.

use std::error::Error;
use std::fs;
use std::io;
use std::path::Path;
use std::sync::{Arc, OnceLock, Weak};

use plainbase_domain::compat::{Clock, SystemClock};
use plainbase_domain::content::TreePath;
use plainbase_domain::model::WriteOutcome;
use plainbase_domain::page::PageId;
use plainbase_domain::principal::{Agent, Human, Principal};
use plainbase_domain::repository::{
    AgentMode, AuditRepository, BindOutcome, ProposalOperation, ProposalRepository, ProposalStatus,
    Role, RoleRepository, StoreError, Supersession,
};
use plainbase_domain::root::{RootName, RootStoreEntry, RootStores, RootedPath, UnavailableCause};
use plainbase_domain::service::{
    ApplyOutcome, CitationFactory, CreateIntent, CreateOutcome, IdProvider, LinkChecker,
    MutatingFacade, PageService, PolicyService, ProposalAuthorLabeler, ProposalFacade,
    ProposalService, ReadFacade, SaveRequest, SaveResult, SearchService, ServiceError,
    UuidV7ProposalIdProvider, WriteOrigin,
};
use plainbase_guard::{
    GuardedMutatingFacade, GuardedMutatingFacadePorts, GuardedProposalFacade,
    GuardedProposalFacadePorts, GuardedReadFacade, GuardedReadFacadePorts, IndexProposalBaseReader,
    TreeJsonCache,
};
use plainbase_testkit::{IndexHarness, with_temp_tree, write_page};
use serde_json::Value;

type TestResult = Result<(), Box<dyn Error + Send + Sync>>;

#[derive(Debug)]
struct GuardedFacades {
    mutate: Arc<GuardedMutatingFacade>,
    proposals: Arc<GuardedProposalFacade>,
    read: GuardedReadFacade,
}

impl GuardedFacades {
    fn new(harness: &IndexHarness, enforced: bool) -> Self {
        let stores = Arc::new(RootStores::new(
            harness
                .actual_sources()
                .iter()
                .map(|source| {
                    (
                        source.root.name.clone(),
                        RootStoreEntry {
                            store: Arc::clone(&source.store),
                            manifests: source.manifests.clone(),
                        },
                    )
                })
                .collect(),
        ));
        let policy = Arc::new(PolicyService::new(
            harness.role_repository.clone(),
            harness.api_token_repository.clone(),
            harness.audit_repository.clone(),
            harness.identity_provider.clone(),
            Arc::new(SystemClock),
            enforced,
            |_| true,
        ));
        let labeler = Arc::new(ProposalAuthorLabeler::new(
            harness.api_token_repository.clone(),
            harness.user_repository.clone(),
        ));
        let proposal_index = harness.builder.clone();
        let status_resolver = harness.resolver.clone();
        let eligibility_resolver = harness.resolver.clone();
        let availability = harness.availability.clone();
        let proposals = Arc::new(ProposalService::new(
            harness.proposal_repository.clone(),
            CitationFactory,
            Arc::new(IndexProposalBaseReader::new(
                Box::new(move || proposal_index.current()),
                stores.clone(),
                harness.absence.clone(),
                harness.policies.clone(),
            )),
            Arc::new(UuidV7ProposalIdProvider),
            Arc::new(SystemClock),
            Box::new(move |root| status_resolver.status_of(root, &availability.current())),
            Box::new(move |row| eligibility_resolver.proposal_eligible(row)),
        ));

        // Downgrades return through the proposal guard. Approval goes back through the mutation
        // guard. The weak link lets the fixture release both facades and their stores on teardown.
        let proposal_link = Arc::new(OnceLock::<Weak<GuardedProposalFacade>>::new());
        let lookup = Arc::clone(&proposal_link);
        let mutate = Arc::new(GuardedMutatingFacade::new(GuardedMutatingFacadePorts {
            policy: policy.clone(),
            write_pipeline: Arc::new(harness.write_pipeline(None, None, None)),
            index_builder: harness.builder.clone(),
            stores: stores.clone(),
            availability: harness.availability.clone(),
            resolver: harness.resolver.clone(),
            absence: harness.absence.clone(),
            proposals: Box::new(move || {
                lookup
                    .get()?
                    .upgrade()
                    .map(|facade| facade as Arc<dyn ProposalFacade>)
            }),
            agent_direct_commit_globs: Vec::new(),
            proposal_labeler: Some(labeler.clone()),
            policies: harness.policies.clone(),
        }));
        let approval_index = harness.builder.clone();
        let proposals = Arc::new(GuardedProposalFacade::new(GuardedProposalFacadePorts {
            policy: policy.clone(),
            proposals,
            mutate: mutate.clone(),
            labeler,
            id_provider: harness.identity_provider.clone(),
            current_index: Box::new(move || approval_index.current()),
            resolver: harness.resolver.clone(),
            availability: harness.availability.clone(),
            absence: harness.absence.clone(),
            policies: harness.policies.clone(),
        }));
        proposal_link.get_or_init(|| Arc::downgrade(&proposals));

        let read = GuardedReadFacade::new(GuardedReadFacadePorts {
            policy,
            page_service: Arc::new(PageService::new(
                harness.builder.clone(),
                harness.registry.clone(),
                CitationFactory,
            )),
            index_builder: harness.builder.clone(),
            search_service: Arc::new(SearchService::with_availability(
                harness.search_provider.clone(),
                harness.builder.clone(),
                harness.availability.clone(),
                harness.policies.clone(),
            )),
            alias_registry: harness.registry.clone(),
            link_checker: LinkChecker,
            registry: harness.root_registry.clone(),
            availability: harness.availability.clone(),
            resolver: harness.resolver.clone(),
            absence: harness.absence.clone(),
            stores,
            histories: harness
                .actual_sources()
                .iter()
                .map(|source| (source.root.name.clone(), Arc::clone(&source.history)))
                .collect(),
            policies: harness.policies.clone(),
            public: false,
            themes: Default::default(),
        });
        Self {
            mutate,
            proposals,
            read,
        }
    }
}

fn with_guarded_tree(
    enforced: bool,
    run: impl FnOnce(&Path, &IndexHarness, &GuardedFacades) -> TestResult,
) -> TestResult {
    with_temp_tree(
        |root| {
            Ok(write_page(
                root,
                "doc.md",
                "---\ntitle: Doc\n---\n\n# Doc\n\noriginal.\n",
            )?)
        },
        |root| {
            let harness = IndexHarness::new(root)?;
            harness.builder.rebuild()?;
            let facades = GuardedFacades::new(&harness, enforced);
            let result = run(root, &harness, &facades);
            drop(facades);
            result.and(harness.close())
        },
    )
}

fn human(harness: &IndexHarness, external_id: &str, role: Role) -> Result<Principal, StoreError> {
    harness
        .role_repository
        .upsert("builtin", external_id, role, SystemClock.now())?;
    Ok(Principal::Human(Human {
        issuer: "builtin".into(),
        external_id: external_id.into(),
    }))
}

#[test]
fn save_editor_mints_the_grant_and_writes_save_viewer_throws_and_never_reaches_the_mutator()
-> TestResult {
    with_guarded_tree(true, |root, harness, facades| {
        let editor = human(harness, "editor", Role::Editor)?;
        let viewer = human(harness, "viewer", Role::Viewer)?;
        let snapshot = harness.builder.current();
        let [page] = snapshot.pages() else {
            panic!("expected only the fixture page");
        };
        let edited = b"---\ntitle: Doc\n---\n\n# Doc\n\nedited by editor.\n";

        // The caller supplies an id, hash and bytes. The guard resolves the path and mints the
        // grant the write pipeline needs to change the file.
        let saved = facades.mutate.save(
            &editor,
            SaveRequest::new(page.id, page.content_hash.clone(), edited.to_vec(), None),
        )?;
        assert!(
            matches!(saved, SaveResult::Written(WriteOutcome::Written { .. })),
            "{saved:?}"
        );
        assert_eq!(fs::read(root.join("doc.md"))?, edited);

        let refreshed = harness.builder.current();
        let [page] = refreshed.pages() else {
            panic!("expected only the refreshed fixture page");
        };
        let viewer_bytes = b"---\ntitle: Doc\n---\n\n# Doc\n\nedited by viewer.\n";
        let denied = facades.mutate.save(
            &viewer,
            SaveRequest::new(
                page.id,
                page.content_hash.clone(),
                viewer_bytes.to_vec(),
                None,
            ),
        );
        assert!(matches!(denied, Err(ServiceError::Denied(_))), "{denied:?}");
        assert_eq!(fs::read(root.join("doc.md"))?, edited);
        Ok(())
    })
}

#[test]
fn a_denied_save_audits_exactly_one_denied_edit_row_the_audited_edit_check_precedes_any_read()
-> TestResult {
    with_guarded_tree(true, |_, harness, facades| {
        let viewer = human(harness, "viewer", Role::Viewer)?;
        let snapshot = harness.builder.current();
        let [page] = snapshot.pages() else {
            panic!("expected only the fixture page");
        };
        // The audited edit check must run before an unaudited read can stop the save.
        let denied = facades.mutate.save(
            &viewer,
            SaveRequest::new(page.id, page.content_hash.clone(), b"x".to_vec(), None),
        );
        assert!(matches!(denied, Err(ServiceError::Denied(_))), "{denied:?}");
        let rows = harness.audit_repository.recent(10)?;
        let [row] = rows.as_slice() else {
            panic!("expected one denied edit audit row, got {rows:?}");
        };
        assert_eq!(row.action, "EDIT");
        assert_eq!(row.decision, "denied");
        // The root tells the auditor which tree the request tried to change.
        assert_eq!(row.resource, format!("docs:{}", page.id));
        Ok(())
    })
}

#[test]
fn rescan_is_manage_gated_viewer_denied_admin_reaches_the_rebuild() -> TestResult {
    with_guarded_tree(true, |_, harness, facades| {
        let viewer = human(harness, "viewer", Role::Viewer)?;
        let admin = human(harness, "admin", Role::Admin)?;
        let before = harness.builder.current();

        let denied = facades.mutate.rescan(&viewer);
        assert!(matches!(denied, Err(ServiceError::Denied(_))), "{denied:?}");
        assert!(Arc::ptr_eq(&before, &harness.builder.current()));

        let after = facades.mutate.rescan(&admin)?;
        assert_eq!(after.pages().len(), 1);
        assert!(!Arc::ptr_eq(&before, &after));
        assert!(Arc::ptr_eq(&after, &harness.builder.current()));
        Ok(())
    })
}

#[test]
fn approved_out_of_glob_create_lands_the_proposal_apply_bypass_an_off_mode_agent_approver_still_lands_keys_on_write_origin_not_principal()
-> TestResult {
    assert_approved_create(true, AgentMode::Commit, "guides/landed.md", "Landed")?;
    assert_approved_create(false, AgentMode::Propose, "guides/offmode.md", "OffMode")
}

fn assert_approved_create(enforced: bool, mode: AgentMode, path: &str, title: &str) -> TestResult {
    with_guarded_tree(enforced, |root, harness, facades| {
        let agent = Principal::Agent(Agent {
            token_id: harness.api_tokens.mint("ci", mode, None)?.id,
        });
        let page_id = harness.identity_provider.next();
        let bytes = format!("---\nid: {page_id}\ntitle: \"{title}\"\n---\n\n# body\n").into_bytes();
        let degraded = facades.mutate.create(
            &agent,
            CreateIntent {
                page_id,
                root: RootName::PRIMARY,
                path: TreePath::require(path)?,
                bytes: bytes.clone(),
                author: None,
                committer: None,
            },
            WriteOrigin::DirectPut,
        )?;
        let CreateOutcome::DegradedToProposal { proposal_id, .. } = degraded else {
            panic!("expected a proposal for the direct agent create, got {degraded:?}");
        };
        let pending = harness.proposal_repository.find_by_id(proposal_id)?;
        assert_eq!(
            pending.map(|row| (row.status, row.operation, row.page_id)),
            Some((
                ProposalStatus::Pending,
                ProposalOperation::Create,
                Some(page_id)
            ))
        );
        let target = root.join(path);
        assert!(!target.try_exists()?);

        // Open mode lets the same agent approve. The write origin must bypass a second downgrade
        // even though the approver still has no direct-commit permission for this path.
        let approver = if enforced {
            human(harness, "admin", Role::Admin)?
        } else {
            agent
        };
        let outcome = facades.proposals.approve(&approver, proposal_id);
        let on_disk = fs::read(&target);
        let row_status = harness
            .proposal_repository
            .find_by_id(proposal_id)?
            .map(|row| row.status);
        assert!(
            matches!(outcome, Ok(ApplyOutcome::Applied { .. }))
                && on_disk.as_deref().is_ok_and(|actual| actual == bytes)
                && row_status == Some(ProposalStatus::Applied),
            "approve returned {outcome:?}, disk read was {on_disk:?}, proposal status was {row_status:?}",
        );
        assert_eq!(harness.proposal_repository.all()?.len(), 1);
        Ok(())
    })
}

fn copy_fixture_tree(source: &Path, target: &Path) -> io::Result<()> {
    fs::create_dir_all(target)?;
    for entry in fs::read_dir(source)? {
        let entry = entry?;
        let destination = target.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_fixture_tree(&entry.path(), &destination)?;
        } else {
            fs::copy(entry.path(), destination)?;
        }
    }
    Ok(())
}

#[test]
fn tree_json_is_memoized_per_snapshot_and_invalidated_by_a_rescan() -> TestResult {
    let copy_demo_docs = |root: &Path| -> TestResult {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../fixtures/demo-docs");
        Ok(copy_fixture_tree(&fixture, root)?)
    };
    with_temp_tree(copy_demo_docs, |root| {
        let harness = IndexHarness::new(root)?;
        let deploy_guide = RootedPath {
            root: RootName::PRIMARY,
            path: TreePath::require("guides/deploy-guide.md")?,
        };
        let deploy_guide_id = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?;
        assert_eq!(
            harness
                .id_map
                .bind(&deploy_guide, deploy_guide_id, false, &Supersession::none())?,
            BindOutcome::Bound
        );
        harness.builder.rebuild()?;
        let facades = GuardedFacades::new(&harness, true);
        let admin = human(&harness, "admin", Role::Admin)?;
        // Guarded reads return an owned string. Use a cache on the same publishers to observe
        // memo identity, and check the guarded read's returned bytes against it.
        let cache = TreeJsonCache::new(
            harness.builder.clone(),
            harness.root_registry.clone(),
            harness.availability.clone(),
            false,
        );
        let availability = harness.availability.current();
        let first = cache.current()?;
        assert!(Arc::ptr_eq(&first, &cache.current()?));
        assert_eq!(facades.read.tree(&admin)?, first.as_ref());
        let before: Value = serde_json::from_str(&first)?;
        assert_eq!(before["roots"][0]["root"], "docs");
        assert_eq!(
            before["roots"][0]["tree"]["children"][2]["path"],
            "README.md"
        );

        facades.mutate.rescan(&admin)?;
        assert!(Arc::ptr_eq(&availability, &harness.availability.current()));
        let second = cache.current()?;
        assert!(!Arc::ptr_eq(&first, &second));
        assert_eq!(first, second);
        assert!(Arc::ptr_eq(&second, &cache.current()?));
        assert_eq!(facades.read.tree(&admin)?, second.as_ref());

        // A watcher outage can change availability while the published index still contains the pages.
        let snapshot = harness.builder.current();
        harness
            .availability
            .mark_unavailable(&RootName::PRIMARY, UnavailableCause::WatcherFailed);
        assert!(Arc::ptr_eq(&snapshot, &harness.builder.current()));
        let unavailable = cache.current()?;
        assert!(!Arc::ptr_eq(&second, &unavailable));
        let guarded = facades.read.tree(&admin)?;
        assert_eq!(guarded, unavailable.as_ref());
        let after: Value = serde_json::from_str(&guarded)?;
        assert_eq!(after["roots"][0]["root"], "docs");
        assert_eq!(after["roots"][0]["available"], false);
        assert!(
            after["roots"][0]["tree"]["children"]
                .as_array()
                .is_some_and(Vec::is_empty)
        );
        drop(facades);
        harness.close()
    })
}
