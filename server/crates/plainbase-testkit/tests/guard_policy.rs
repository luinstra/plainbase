//! The guarded facades are assembled here as the server assembles them, over a real index harness. Each guarded
//! context takes its own content policies. The harness keeps allow-all policies, so content a context hides is still
//! indexed and still written by the shared pipeline: only the guarded surface hides it.

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, Weak};

use indexmap::{IndexMap, IndexSet};
use plainbase_domain::compat::SystemClock;
use plainbase_domain::content::{
    CasResult, ContentEntry, ContentPathPolicy, ContentStat, ContentStore, CreateResult,
    ScanResult, StoreRead, TreePath, WatchCallbacks, WatchHandle,
};
use plainbase_domain::history::CommitIdentity;
use plainbase_domain::model::WriteOutcome;
use plainbase_domain::page::{IndexedPage, PageId, ProposalId};
use plainbase_domain::principal::{Agent, EditGrant, Human, Principal, approve_grant_for_tests};
use plainbase_domain::repository::{
    AgentMode, BindOutcome, ProposalOperation, ProposalRepository, ProposalRow, ProposalStatus,
    RetirementRepository, Supersession,
};
use plainbase_domain::root::{
    AbsenceProof, AcceptedSource, BindingRef, RootName, RootRegistry, RootStoreEntry, RootStores,
    RootedPageId, RootedPath, UnavailableCause,
};
use plainbase_domain::service::{
    AbsenceClassifier, ApplyOutcome, CitationFactory, Create, CreateIntent, CreateOutcome, Edit,
    IdProvider, IndexBuilderSource, LinkChecker, PageRootResolver, PageService,
    PermalinkResolution, PolicyService, ProposalApprover, ProposalAuthorLabeler, ProposalFacade,
    ProposalService, ProposeCommand, ProposeOutcome, ReadFacade, RebaseOutcome, RejectOutcome,
    RootStoreError, SaveRequest, SaveResult, SearchService, ServiceError, UuidV7IdProvider,
    UuidV7ProposalIdProvider, WriteOrigin,
};
use plainbase_fs::LocalContentStore;
use plainbase_git::NoOpHistoryProvider;
use plainbase_guard::{
    GuardedMutatingFacade, GuardedMutatingFacadePorts, GuardedProposalFacade,
    GuardedProposalFacadePorts, GuardedReadFacade, GuardedReadFacadePorts, IndexProposalBaseReader,
};
use plainbase_testkit::{
    IndexHarness, IndexHarnessOptions, allow_all_policies, local_root, with_temp_tree, write_page,
};
use time::OffsetDateTime;

type TestResult<T = ()> = Result<T, Box<dyn Error + Send + Sync>>;
type Policies = IndexMap<RootName, Arc<ContentPathPolicy>>;

const ANONYMOUS: Principal = Principal::Anonymous;
const EXCLUDED: &str = "target_path is excluded by the root content policy.";
const STANDALONE_DIAGRAM: &str = "standalone Mermaid diagram document writes are unsupported";

/// One guarded context: the three facades a request reaches, wired to one set of content policies.
struct Facades {
    mutate: Arc<GuardedMutatingFacade>,
    proposals: Arc<GuardedProposalFacade>,
    read: GuardedReadFacade,
}

impl Facades {
    /// Open-mode facades over the harness's repositories and its own write pipeline. `policies` reach the resolver,
    /// the absence classifier, the proposal service and every facade, but not the harness.
    fn new(harness: &IndexHarness, policies: Policies) -> Self {
        let stores = root_stores(harness);
        let resolver = Arc::new(PageRootResolver::new(
            harness.id_map.clone(),
            harness.root_registry.clone(),
            policies.clone(),
        ));
        let absence = Arc::new(AbsenceClassifier::new(
            harness.id_map.clone(),
            policies.clone(),
        ));
        let editable = harness.root_registry.clone();
        let discussions = harness.root_registry.clone();
        let policy = Arc::new(
            PolicyService::new(
                harness.role_repository.clone(),
                harness.api_token_repository.clone(),
                harness.audit_repository.clone(),
                harness.identity_provider.clone(),
                Arc::new(SystemClock),
                false,
                move |root| {
                    discussions
                        .by_name(root)
                        .is_some_and(|root| root.discussions_enabled)
                },
            )
            .with_editable_of(move |root| editable.by_name(root).is_some_and(|root| root.editable)),
        );
        let labeler = Arc::new(ProposalAuthorLabeler::new(
            harness.api_token_repository.clone(),
            harness.user_repository.clone(),
        ));

        // Downgrades return through the proposal guard and approval goes back through the mutation guard. The weak
        // link lets the test release both facades and their stores before the harness closes.
        let proposal_link = Arc::new(OnceLock::<Weak<GuardedProposalFacade>>::new());
        let lookup = Arc::clone(&proposal_link);
        let mutate = Arc::new(GuardedMutatingFacade::new(GuardedMutatingFacadePorts {
            policy: policy.clone(),
            write_pipeline: Arc::new(harness.write_pipeline(None, None, None)),
            index_builder: harness.builder.clone(),
            stores: stores.clone(),
            availability: harness.availability.clone(),
            resolver: resolver.clone(),
            absence: absence.clone(),
            proposals: Box::new(move || {
                lookup
                    .get()?
                    .upgrade()
                    .map(|facade| facade as Arc<dyn ProposalFacade>)
            }),
            agent_direct_commit_globs: Vec::new(),
            proposal_labeler: Some(labeler.clone()),
            policies: policies.clone(),
        }));
        let approval_index = harness.builder.clone();
        let proposals = Arc::new(GuardedProposalFacade::new(GuardedProposalFacadePorts {
            policy: policy.clone(),
            proposals: Arc::new(proposal_service(harness, &policies)),
            mutate: mutate.clone(),
            labeler,
            id_provider: harness.identity_provider.clone(),
            current_index: Box::new(move || approval_index.current()),
            resolver: resolver.clone(),
            availability: harness.availability.clone(),
            absence: absence.clone(),
            policies: policies.clone(),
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
                policies.clone(),
            )),
            alias_registry: harness.registry.clone(),
            link_checker: LinkChecker,
            registry: harness.root_registry.clone(),
            availability: harness.availability.clone(),
            resolver,
            absence,
            stores,
            histories: harness
                .actual_sources()
                .iter()
                .map(|source| (source.root.name.clone(), Arc::clone(&source.history)))
                .collect(),
            policies,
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

/// The proposal service with its base reader, root status and recovery eligibility all scoped to `policies`.
fn proposal_service(harness: &IndexHarness, policies: &Policies) -> ProposalService {
    let resolver = Arc::new(PageRootResolver::new(
        harness.id_map.clone(),
        harness.root_registry.clone(),
        policies.clone(),
    ));
    let index = harness.builder.clone();
    let status = resolver.clone();
    let availability = harness.availability.clone();
    ProposalService::new(
        harness.proposal_repository.clone(),
        CitationFactory,
        Arc::new(IndexProposalBaseReader::new(
            Box::new(move || index.current()),
            root_stores(harness),
            Arc::new(AbsenceClassifier::new(
                harness.id_map.clone(),
                policies.clone(),
            )),
            policies.clone(),
        )),
        Arc::new(UuidV7ProposalIdProvider),
        Arc::new(SystemClock),
        Box::new(move |root| status.status_of(root, &availability.current())),
        Box::new(move |row| resolver.proposal_eligible(row)),
    )
}

/// Only the roots the builder actually scans have a store.
fn root_stores(harness: &IndexHarness) -> Arc<RootStores> {
    Arc::new(RootStores::new(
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
    ))
}

fn all_policies(harness: &IndexHarness) -> Policies {
    allow_all_policies(
        harness
            .root_registry
            .roots()
            .iter()
            .map(|root| root.name.clone()),
    )
}

fn primary_policy(
    file_eligibility: impl Fn(&TreePath) -> bool + Send + Sync + 'static,
) -> Policies {
    IndexMap::from([(
        RootName::PRIMARY,
        Arc::new(ContentPathPolicy::create(
            file_eligibility,
            |_| true,
            |_| true,
        )),
    )])
}

/// A file somewhere below the top-level `folder`, as a `folder/` prefix of the path text would match.
fn under(path: &TreePath, folder: &str) -> bool {
    matches!(path.segments(), [first, _, ..] if first == folder)
}

fn hidden_under_private() -> Policies {
    primary_policy(|path| !under(path, "private"))
}

fn single_page(harness: &IndexHarness) -> TestResult<Arc<IndexedPage>> {
    match harness.builder.current().pages() {
        [page] => Ok(page.clone()),
        pages => Err(format!("expected one indexed page, got {}", pages.len()).into()),
    }
}

/// Retires `id`'s binding at `path` with an accepted operator proof, the deletion the operator confirms.
fn retire(harness: &IndexHarness, root: &RootName, path: &TreePath, id: PageId) -> TestResult {
    let proof = AbsenceProof::accepted(
        root.clone(),
        AcceptedSource::Operator,
        harness.retirements.observation(root)?,
        harness.retirements.binding_epoch(root)?,
        IndexSet::from([BindingRef {
            path: path.clone(),
            id,
        }]),
    )?;
    harness
        .retirements
        .apply_proofs(&[proof], &HashSet::new(), &HashSet::new, &[])?;
    Ok(())
}

/// The supersession a scan grants when it witnessed `page` at its indexed path, so the id can move away from it.
fn moved_from(page: &IndexedPage) -> Supersession {
    Supersession::new(
        HashSet::from([RootedPath {
            root: page.root.clone(),
            path: page.path.clone(),
        }]),
        HashSet::from([page.root.clone()]),
        HashSet::from([page.root.clone()]),
        HashSet::new(),
        Box::new(|_| true),
    )
}

fn edit(page: &IndexedPage, proposed_content: Vec<u8>, rationale: &str) -> ProposeCommand {
    ProposeCommand::Edit(Edit {
        page_id: page.id,
        base_hash: page.content_hash.clone(),
        client_target_path: None,
        proposed_content,
        rationale: rationale.to_owned(),
        root: Some(page.root.clone()),
    })
}

fn create(target_path: &TreePath, proposed_content: &[u8], rationale: &str) -> ProposeCommand {
    ProposeCommand::Create(Create {
        root: RootName::PRIMARY,
        target_path: target_path.clone(),
        proposed_content: proposed_content.to_vec(),
        rationale: rationale.to_owned(),
        page_id: None,
    })
}

fn created(outcome: ProposeOutcome) -> TestResult<ProposalId> {
    match outcome {
        ProposeOutcome::Created { id, .. } => Ok(id),
        other => Err(format!("expected a created proposal, got {other:?}").into()),
    }
}

fn status(harness: &IndexHarness, id: ProposalId) -> TestResult<Option<ProposalStatus>> {
    Ok(harness
        .proposal_repository
        .find_by_id(id)?
        .map(|row| row.status))
}

fn commit_agent(harness: &IndexHarness) -> TestResult<Principal> {
    Ok(Principal::Agent(Agent {
        token_id: harness.api_tokens.mint("ci", AgentMode::Commit, None)?.id,
    }))
}

/// Every proposal read and decision answers as though the row did not exist.
fn assert_proposal_hidden(facades: &Facades, id: ProposalId) -> TestResult {
    assert!(facades.proposals.list(&ANONYMOUS)?.is_empty());
    assert!(facades.proposals.get(&ANONYMOUS, id)?.is_none());
    let rejected = facades.proposals.reject(&ANONYMOUS, id, Some("no"))?;
    assert!(matches!(rejected, RejectOutcome::NotFound), "{rejected:?}");
    let approved = facades.proposals.approve(&ANONYMOUS, id)?;
    assert!(matches!(approved, ApplyOutcome::NotFound), "{approved:?}");
    let rebased = facades.proposals.rebase(&ANONYMOUS, id)?;
    assert!(matches!(rebased, RebaseOutcome::NotFound), "{rebased:?}");
    Ok(())
}

/// Every stored column of a proposal row, so a recovery that rewrites any of them is visible.
#[derive(Debug, PartialEq)]
struct RowSnapshot {
    id: ProposalId,
    operation: ProposalOperation,
    page_id: Option<PageId>,
    root: RootName,
    base_hash: Option<String>,
    target_path: TreePath,
    proposed_content: Vec<u8>,
    rationale: String,
    diff_artifact: String,
    status: ProposalStatus,
    author_issuer: String,
    author_external_id: String,
    author_label: String,
    approver_issuer: Option<String>,
    approver_external_id: Option<String>,
    decision_comment: Option<String>,
    created_at: OffsetDateTime,
    decided_at: Option<OffsetDateTime>,
    applied_commit: Option<String>,
    status_reason: Option<String>,
}

fn stored_row(harness: &IndexHarness, id: ProposalId) -> TestResult<ProposalRow> {
    Ok(harness
        .proposal_repository
        .find_by_id(id)?
        .ok_or_else(|| format!("proposal {id:?} is not stored"))?)
}

fn row_snapshot(harness: &IndexHarness, id: ProposalId) -> TestResult<RowSnapshot> {
    let row = stored_row(harness, id)?;
    Ok(RowSnapshot {
        id: row.id,
        operation: row.operation,
        page_id: row.page_id,
        root: row.root,
        base_hash: row.base_hash,
        target_path: row.target_path,
        proposed_content: row.proposed_content,
        rationale: row.rationale,
        diff_artifact: row.diff_artifact,
        status: row.status,
        author_issuer: row.author_issuer,
        author_external_id: row.author_external_id,
        author_label: row.author_label,
        approver_issuer: row.approver_issuer,
        approver_external_id: row.approver_external_id,
        decision_comment: row.decision_comment,
        created_at: row.created_at,
        decided_at: row.decided_at,
        applied_commit: row.applied_commit,
        status_reason: row.status_reason,
    })
}

/// Writes a proposal's stored bytes where its apply would have put them, as an apply interrupted after the write.
fn land(harness: &IndexHarness, root: &Path, target: &TreePath, id: ProposalId) -> TestResult {
    let row = stored_row(harness, id)?;
    Ok(write_page(
        root,
        &target.value(),
        std::str::from_utf8(&row.proposed_content)?,
    )?)
}

/// Counts classified reads, the reads proposal recovery makes when it inspects a target's bytes.
struct ReadCountingStore {
    delegate: LocalContentStore,
    classified_reads: AtomicUsize,
}

impl ReadCountingStore {
    fn new(delegate: LocalContentStore) -> Self {
        Self {
            delegate,
            classified_reads: AtomicUsize::new(0),
        }
    }

    fn classified_reads(&self) -> usize {
        self.classified_reads.load(Ordering::SeqCst)
    }

    fn reset_reads(&self) {
        self.classified_reads.store(0, Ordering::SeqCst);
    }
}

impl ContentStore for ReadCountingStore {
    fn read_classified(&self, path: &TreePath) -> Result<StoreRead, RootStoreError> {
        let read = self.delegate.read_classified(path)?;
        self.classified_reads.fetch_add(1, Ordering::SeqCst);
        Ok(read)
    }

    fn available(&self) -> Result<bool, RootStoreError> {
        self.delegate.available()
    }

    fn scan(&self) -> Result<ScanResult, RootStoreError> {
        self.delegate.scan()
    }

    fn read(&self, path: &TreePath) -> Result<Option<Vec<u8>>, RootStoreError> {
        self.delegate.read(path)
    }

    fn list(&self, dir: Option<&TreePath>) -> Vec<ContentEntry> {
        self.delegate.list(dir)
    }

    fn stat(&self, path: &TreePath) -> Option<ContentStat> {
        self.delegate.stat(path)
    }

    fn write(&self, path: &TreePath, bytes: &[u8]) -> Result<(), RootStoreError> {
        self.delegate.write(path, bytes)
    }

    fn compare_and_swap_write(
        &self,
        path: &TreePath,
        base_hash: &str,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CasResult, RootStoreError> {
        self.delegate
            .compare_and_swap_write(path, base_hash, bytes, hasher)
    }

    fn create_exclusive(
        &self,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.delegate.create_exclusive(path, bytes, hasher)
    }

    fn write_asset_exclusive(
        &self,
        grant: &EditGrant,
        path: &TreePath,
        bytes: &[u8],
        hasher: &dyn Fn(&[u8]) -> String,
    ) -> Result<CreateResult, RootStoreError> {
        self.delegate
            .write_asset_exclusive(grant, path, bytes, hasher)
    }

    fn watch(&self, callbacks: WatchCallbacks) -> Result<Box<dyn WatchHandle>, RootStoreError> {
        self.delegate.watch(callbacks)
    }
}

fn counting_harness(root: &Path) -> TestResult<(Arc<ReadCountingStore>, IndexHarness)> {
    let store = Arc::new(ReadCountingStore::new(LocalContentStore::new(
        root.to_owned(),
    )?));
    let harness = IndexHarness::with_options(
        root,
        IndexHarnessOptions {
            content_store: Some(store.clone()),
            ..IndexHarnessOptions::default()
        },
    )?;
    Ok((store, harness))
}

#[test]
fn hidden_live_and_retired_content_stays_an_ordinary_rest_miss_including_assets() -> TestResult {
    with_temp_tree(
        |root| {
            write_page(root, "private/page.md", "# Private\n")?;
            Ok(write_page(root, "private/diagram.bin", "private asset")?)
        },
        |root| {
            let harness = IndexHarness::new(root)?;
            harness.builder.rebuild()?;
            let page = single_page(&harness)?;
            let hidden = Facades::new(&harness, hidden_under_private());

            // This covers the guarded permalink reads; the HTTP responses for the page, its permalinks and the asset
            // are not exercised here.
            retire(&harness, &page.root, &page.path, page.id)?;
            assert_eq!(
                hidden.read.permalink(&ANONYMOUS, page.id)?,
                PermalinkResolution::Unknown
            );
            assert_eq!(
                hidden.read.permalink_at(&ANONYMOUS, &page.root, page.id)?,
                PermalinkResolution::Unknown
            );
            drop(hidden);
            harness.close()
        },
    )
}

#[test]
fn hidden_proposals_disclose_nothing_and_remain_pending_until_the_target_is_re_included()
-> TestResult {
    with_temp_tree(
        |root| Ok(write_page(root, "private/page.md", "# Private\n\nold\n")?),
        |root| {
            let harness = IndexHarness::new(root)?;
            harness.builder.rebuild()?;
            let visible = Facades::new(&harness, all_policies(&harness));
            let page = single_page(&harness)?;
            let alias = TreePath::require("old-private")?;
            harness.registry.register(
                &RootedPath {
                    root: page.root.clone(),
                    path: alias.clone(),
                },
                &page.rooted(),
            )?;
            let created = created(visible.proposals.propose(
                &ANONYMOUS,
                edit(&page, b"# Private\n\nnew\n".to_vec(), "update"),
            )?)?;
            let hidden_path = page.path.clone();
            let hidden = Facades::new(&harness, primary_policy(move |path| *path != hidden_path));

            assert_proposal_hidden(&hidden, created)?;
            assert_eq!(status(&harness, created)?, Some(ProposalStatus::Pending));
            assert!(hidden.read.page_by_id(&ANONYMOUS, page.id, None)?.is_none());
            assert!(
                hidden
                    .read
                    .page_by_id(&ANONYMOUS, page.id, Some(&page.root))?
                    .is_none()
            );
            assert_eq!(
                hidden.read.permalink(&ANONYMOUS, page.id)?,
                PermalinkResolution::Unknown
            );
            assert_eq!(
                hidden.read.permalink_at(&ANONYMOUS, &page.root, page.id)?,
                PermalinkResolution::Unknown
            );
            assert_eq!(
                hidden
                    .read
                    .resolve_root_content_redirect(&ANONYMOUS, &page.root, &alias)?,
                None
            );
            assert!(
                hidden
                    .read
                    .page_by_url_path(&ANONYMOUS, &page.root, &alias)?
                    .is_none()
            );
            assert_eq!(
                hidden.mutate.save(
                    &ANONYMOUS,
                    SaveRequest::new(
                        page.id,
                        page.content_hash.clone(),
                        b"# Private\n\nforbidden\n".to_vec(),
                        Some(page.root.clone()),
                    ),
                )?,
                SaveResult::PageNotFound
            );

            assert!(visible.proposals.get(&ANONYMOUS, created)?.is_some());
            assert_eq!(status(&harness, created)?, Some(ProposalStatus::Pending));
            drop((visible, hidden));
            harness.close()
        },
    )
}

#[test]
fn a_live_folder_url_shadows_an_alias_and_an_uncontested_alias_still_answers() -> TestResult {
    with_temp_tree(
        |root| {
            write_page(root, "bar.md", "# Bar\n")?;
            Ok(write_page(root, "foo/index.md", "# Foo Index\n")?)
        },
        |root| {
            let harness = IndexHarness::new(root)?;
            harness.builder.rebuild()?;
            let docs = RootName::PRIMARY;
            let snapshot = harness.builder.current();
            let bar = snapshot
                .by_url_path()
                .get(&RootedPath {
                    root: docs.clone(),
                    path: TreePath::require("bar")?,
                })
                .ok_or("expected the indexed bar page")?
                .rooted();
            let gone = TreePath::require("gone")?;
            let foo = TreePath::require("foo")?;
            for path in [&gone, &foo] {
                harness.registry.register(
                    &RootedPath {
                        root: docs.clone(),
                        path: path.clone(),
                    },
                    &bar,
                )?;
            }
            let context = Facades::new(&harness, all_policies(&harness));
            let resolve = |path: &TreePath| -> TestResult<_> {
                Ok((
                    context
                        .read
                        .resolve_root_content_redirect(&ANONYMOUS, &docs, path)?,
                    context
                        .read
                        .page_by_url_path(&ANONYMOUS, &docs, path)?
                        .map(|payload| payload.page.rooted()),
                ))
            };
            assert_eq!(resolve(&gone)?, (Some("/docs/bar".into()), Some(bar)));
            assert_eq!(resolve(&foo)?, (None, None));
            drop(context);
            harness.close()
        },
    )
}

#[test]
fn folder_alias_shadowing_does_not_check_an_unavailable_target_root() -> TestResult {
    with_temp_tree(
        |root| Ok(write_page(root, "foo/index.md", "# Foo Index\n")?),
        |root| {
            let archive = local_root("archive", &root.join("archive"), true)?;
            let target = RootedPageId {
                root: archive.name.clone(),
                id: PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a")?,
            };
            let registry = Arc::new(RootRegistry::of(vec![
                local_root("docs", root, true)?,
                archive,
            ])?);
            let harness = IndexHarness::with_options(
                root,
                IndexHarnessOptions {
                    root_registry: Some(registry),
                    ..IndexHarnessOptions::default()
                },
            )?;
            harness.builder.rebuild()?;
            let target_path = RootedPath {
                root: target.root.clone(),
                path: TreePath::require("bar.md")?,
            };
            assert_eq!(
                harness
                    .id_map
                    .bind(&target_path, target.id, true, &Supersession::none())?,
                BindOutcome::Bound
            );
            assert!(harness.resolver.binds_live(&target.root, target.id)?);
            assert!(harness.builder.current().page_at(&target).is_none());
            harness
                .availability
                .mark_unavailable(&target.root, UnavailableCause::MissingAtBoot);
            let alias = RootedPath {
                root: RootName::PRIMARY,
                path: TreePath::require("foo")?,
            };
            harness.registry.register(&alias, &target)?;
            let context = Facades::new(&harness, all_policies(&harness));
            let outcome = context
                .read
                .page_by_url_path(&ANONYMOUS, &alias.root, &alias.path);
            assert!(matches!(outcome, Ok(None)), "{outcome:?}");
            drop(context);
            harness.close()
        },
    )
}

#[test]
fn deleted_eligible_targets_retain_proposal_decisions_and_terminal_history() -> TestResult {
    with_temp_tree(
        |root| Ok(write_page(root, "page.md", "# Page\n\nold\n")?),
        |root| {
            let harness = IndexHarness::new(root)?;
            harness.builder.rebuild()?;
            let context = Facades::new(&harness, all_policies(&harness));
            let page = single_page(&harness)?;
            let target = root.join(page.path.value());
            let applied = created(context.proposals.propose(
                &ANONYMOUS,
                edit(
                    &page,
                    [fs::read(&target)?.as_slice(), b"\napplied\n"].concat(),
                    "apply before deletion",
                ),
            )?)?;
            let outcome = context.proposals.approve(&ANONYMOUS, applied)?;
            assert!(
                matches!(outcome, ApplyOutcome::Applied { .. }),
                "{outcome:?}"
            );

            let current = single_page(&harness)?;
            let current_bytes = fs::read(&target)?;
            let conflicted = created(context.proposals.propose(
                &ANONYMOUS,
                edit(
                    &current,
                    [current_bytes.as_slice(), b"\nconflict\n"].concat(),
                    "conflict after deletion",
                ),
            )?)?;
            let rejected = created(context.proposals.propose(
                &ANONYMOUS,
                edit(
                    &current,
                    [current_bytes.as_slice(), b"\nreject\n"].concat(),
                    "reject after deletion",
                ),
            )?)?;

            fs::remove_file(&target)?;
            retire(&harness, &current.root, &current.path, current.id)?;
            harness.builder.rebuild()?;

            let outcome = context.proposals.approve(&ANONYMOUS, conflicted)?;
            assert!(
                matches!(outcome, ApplyOutcome::Conflicted { .. }),
                "{outcome:?}"
            );
            assert_eq!(
                status(&harness, conflicted)?,
                Some(ProposalStatus::Conflicted)
            );
            let rebased = context.proposals.rebase(&ANONYMOUS, conflicted)?;
            assert!(matches!(rebased, RebaseOutcome::Gone), "{rebased:?}");
            let row = stored_row(&harness, conflicted)?;
            assert_eq!(row.status, ProposalStatus::Failed);
            assert_eq!(row.status_reason.as_deref(), Some("rebase_target_gone"));
            let outcome = context
                .proposals
                .reject(&ANONYMOUS, rejected, Some("deleted"))?;
            assert!(
                matches!(outcome, RejectOutcome::Rejected { .. }),
                "{outcome:?}"
            );

            let history: HashMap<ProposalId, ProposalStatus> = context
                .proposals
                .list(&ANONYMOUS)?
                .into_iter()
                .map(|view| (view.row.id, view.row.status))
                .collect();
            let terminal = [
                (applied, ProposalStatus::Applied),
                (conflicted, ProposalStatus::Failed),
                (rejected, ProposalStatus::Rejected),
            ];
            for (id, expected) in terminal {
                assert_eq!(history.get(&id), Some(&expected));
            }
            for (id, expected) in terminal {
                let view = context.proposals.get(&ANONYMOUS, id)?;
                assert_eq!(view.map(|view| view.row.status), Some(expected));
            }
            drop(context);
            harness.close()
        },
    )
}

#[test]
fn new_proposals_outside_configured_scope_are_rejected_without_persistence() -> TestResult {
    with_temp_tree(
        |root| Ok(write_page(root, "visible.md", "# Visible\n")?),
        |root| {
            let harness = IndexHarness::new(root)?;
            harness.builder.rebuild()?;
            let context = Facades::new(&harness, primary_policy(|path| under(path, "visible")));

            assert_eq!(
                context.proposals.propose(
                    &ANONYMOUS,
                    create(&TreePath::require("private/new.md")?, b"# New\n", "new"),
                )?,
                ProposeOutcome::InvalidRequest {
                    message: EXCLUDED.to_owned()
                }
            );

            let page_id = harness.identity_provider.next();
            let degraded = context.mutate.create(
                &commit_agent(&harness)?,
                CreateIntent {
                    page_id,
                    root: RootName::PRIMARY,
                    path: TreePath::require("private/degraded.md")?,
                    bytes: format!("---\nid: {page_id}\ntitle: New\n---\n\n# New\n").into_bytes(),
                    author: None,
                    committer: None,
                },
                WriteOrigin::DirectPut,
            )?;
            assert_eq!(
                degraded,
                CreateOutcome::DirectCreated(WriteOutcome::InvalidLocation {
                    reason: EXCLUDED.to_owned()
                })
            );
            assert!(harness.proposal_repository.all()?.is_empty());
            drop(context);
            harness.close()
        },
    )
}

#[test]
fn standalone_mermaid_files_are_refused_by_both_proposal_and_direct_create_guards() -> TestResult {
    with_temp_tree(
        |_| Ok(()),
        |root| {
            let harness = IndexHarness::new(root)?;
            harness.builder.rebuild()?;
            let context = Facades::new(&harness, all_policies(&harness));
            let path = TreePath::require("diagrams/flow.mmd")?;

            assert_eq!(
                context
                    .proposals
                    .propose(&ANONYMOUS, create(&path, b"graph TD\n", "diagram"))?,
                ProposeOutcome::InvalidRequest {
                    message: STANDALONE_DIAGRAM.to_owned()
                }
            );

            let page_id = harness.identity_provider.next();
            assert_eq!(
                context.mutate.create(
                    &commit_agent(&harness)?,
                    CreateIntent {
                        page_id,
                        root: RootName::PRIMARY,
                        path: path.clone(),
                        bytes: b"graph TD\n".to_vec(),
                        author: None,
                        committer: None,
                    },
                    WriteOrigin::DirectPut,
                )?,
                CreateOutcome::DirectCreated(WriteOutcome::InvalidLocation {
                    reason: STANDALONE_DIAGRAM.to_owned()
                })
            );
            assert!(harness.proposal_repository.all()?.is_empty());
            assert!(!root.join(path.value()).try_exists()?);
            drop(context);
            harness.close()
        },
    )
}

#[test]
fn an_edit_proposal_is_hidden_when_its_current_durable_binding_moves_outside_scope() -> TestResult {
    with_temp_tree(
        |root| Ok(write_page(root, "visible/page.md", "# Page\n\nold\n")?),
        |root| {
            let harness = IndexHarness::new(root)?;
            harness.builder.rebuild()?;
            let visible = Facades::new(&harness, all_policies(&harness));
            let page = single_page(&harness)?;
            let created = created(visible.proposals.propose(
                &ANONYMOUS,
                edit(&page, b"# Page\n\nnew\n".to_vec(), "update"),
            )?)?;

            let hidden_path = TreePath::require("private/page.md")?;
            assert_eq!(
                harness.id_map.bind(
                    &RootedPath {
                        root: page.root.clone(),
                        path: hidden_path.clone(),
                    },
                    page.id,
                    true,
                    &moved_from(&page),
                )?,
                BindOutcome::Bound
            );
            let hidden = Facades::new(&harness, primary_policy(|path| under(path, "visible")));
            let assert_hidden_without_mutation = || -> TestResult {
                assert_proposal_hidden(&hidden, created)?;
                assert_eq!(status(&harness, created)?, Some(ProposalStatus::Pending));
                Ok(())
            };

            assert_hidden_without_mutation()?;
            retire(&harness, &page.root, &hidden_path, page.id)?;
            assert_hidden_without_mutation()?;
            drop((visible, hidden));
            harness.close()
        },
    )
}

#[test]
fn interrupted_hidden_edit_and_create_stay_applying_without_reads_and_recover_after_reinclude()
-> TestResult {
    with_temp_tree(
        |root| Ok(write_page(root, "private/edit.md", "# Edit\n\nold\n")?),
        |root| {
            let (store, harness) = counting_harness(root)?;
            harness.builder.rebuild()?;
            let visible = Facades::new(&harness, all_policies(&harness));
            let page = single_page(&harness)?;
            let edit_id = created(
                visible.proposals.propose(
                    &ANONYMOUS,
                    edit(
                        &page,
                        [
                            fs::read(root.join(page.path.value()))?.as_slice(),
                            b"\nlanded edit\n",
                        ]
                        .concat(),
                        "edit",
                    ),
                )?,
            )?;
            let create_path = TreePath::require("private/create.md")?;
            let create_id = created(
                visible
                    .proposals
                    .propose(&ANONYMOUS, create(&create_path, b"# Created\n", "create"))?,
            )?;
            assert!(harness.proposal_repository.claim_applying(edit_id)?);
            assert!(harness.proposal_repository.claim_applying(create_id)?);
            land(&harness, root, &page.path, edit_id)?;
            land(&harness, root, &create_path, create_id)?;
            harness.builder.rebuild()?;

            let before_edit = row_snapshot(&harness, edit_id)?;
            let before_create = row_snapshot(&harness, create_id)?;
            store.reset_reads();

            proposal_service(&harness, &hidden_under_private()).reconcile_applying()?;

            // One check reports all three observations, so a failure shows both rows and the read count together.
            let after_edit = row_snapshot(&harness, edit_id)?;
            let after_create = row_snapshot(&harness, create_id)?;
            let reads = store.classified_reads();
            assert!(
                after_edit == before_edit && after_create == before_create && reads == 0,
                "hidden recovery must leave both rows unchanged without reading content: \
                 edit {before_edit:?} became {after_edit:?}, create {before_create:?} became {after_create:?}, \
                 {reads} classified reads"
            );

            proposal_service(&harness, &all_policies(&harness)).reconcile_applying()?;

            assert_eq!(status(&harness, edit_id)?, Some(ProposalStatus::Applied));
            assert_eq!(status(&harness, create_id)?, Some(ProposalStatus::Applied));
            assert_eq!(store.classified_reads(), 2);
            drop(visible);
            harness.close()
        },
    )
}

#[test]
fn interrupted_eligible_deletion_still_returns_to_pending() -> TestResult {
    with_temp_tree(
        |root| Ok(write_page(root, "gone.md", "# Gone\n\nold\n")?),
        |root| {
            let harness = IndexHarness::new(root)?;
            harness.builder.rebuild()?;
            let context = Facades::new(&harness, all_policies(&harness));
            let page = single_page(&harness)?;
            let created = created(
                context
                    .proposals
                    .propose(&ANONYMOUS, edit(&page, b"# Gone\n\nnew\n".to_vec(), "edit"))?,
            )?;
            assert!(harness.proposal_repository.claim_applying(created)?);
            fs::remove_file(root.join(page.path.value()))?;
            retire(&harness, &page.root, &page.path, page.id)?;
            harness.builder.rebuild()?;

            proposal_service(&harness, &all_policies(&harness)).reconcile_applying()?;

            assert_eq!(status(&harness, created)?, Some(ProposalStatus::Pending));
            drop(context);
            harness.close()
        },
    )
}

#[test]
fn post_claim_recovery_leaves_a_moved_to_hidden_edit_applying_without_reading_content() -> TestResult
{
    with_temp_tree(
        |root| Ok(write_page(root, "visible/page.md", "# Page\n\nold\n")?),
        |root| {
            let (store, harness) = counting_harness(root)?;
            harness.builder.rebuild()?;
            let context = Facades::new(&harness, all_policies(&harness));
            let page = single_page(&harness)?;
            let created = created(
                context
                    .proposals
                    .propose(&ANONYMOUS, edit(&page, b"# Page\n\nnew\n".to_vec(), "edit"))?,
            )?;
            let service = proposal_service(&harness, &hidden_under_private());
            let hidden_path = RootedPath {
                root: page.root.clone(),
                path: TreePath::require("private/page.md")?,
            };
            store.reset_reads();

            let id_map = harness.id_map.clone();
            let moved = page.clone();
            let writer = move |_: &ProposalRow,
                               _: &CommitIdentity,
                               _: &CommitIdentity|
                  -> Result<WriteOutcome, ServiceError> {
                assert_eq!(
                    id_map.bind(&hidden_path, moved.id, true, &moved_from(&moved))?,
                    BindOutcome::Bound
                );
                Err(ServiceError::Internal(
                    "write failed after the durable binding moved".into(),
                ))
            };
            let result = service.apply(
                &approve_grant_for_tests(),
                created,
                &ProposalApprover {
                    issuer: "human".to_owned(),
                    external_id: "u1".to_owned(),
                    label: "Reviewer".to_owned(),
                },
                &writer,
            );
            assert!(
                matches!(&result, Err(ServiceError::Internal(cause))
                    if cause.to_string() == "write failed after the durable binding moved"),
                "{result:?}"
            );

            let status = status(&harness, created)?;
            let reads = store.classified_reads();
            assert!(
                status == Some(ProposalStatus::Applying) && reads == 0,
                "the moved-to-hidden edit must stay APPLYING without a content read: status {status:?}, \
                 {reads} classified reads"
            );
            drop(context);
            harness.close()
        },
    )
}

#[test]
fn a_missing_root_policy_hides_durable_proposals_without_mutation_until_configuration_returns()
-> TestResult {
    with_temp_tree(
        |root| Ok(write_page(root, "page.md", "# Page\n\nold\n")?),
        |root| {
            let harness = IndexHarness::new(root)?;
            harness.builder.rebuild()?;
            let visible = Facades::new(&harness, all_policies(&harness));
            let page = single_page(&harness)?;
            let created = created(
                visible
                    .proposals
                    .propose(&ANONYMOUS, edit(&page, b"# Page\n\nnew\n".to_vec(), "edit"))?,
            )?;
            assert!(harness.proposal_repository.claim_applying(created)?);
            let before = row_snapshot(&harness, created)?;
            let missing = Facades::new(&harness, IndexMap::new());

            assert_proposal_hidden(&missing, created)?;
            proposal_service(&harness, &IndexMap::new()).reconcile_applying()?;
            assert_eq!(row_snapshot(&harness, created)?, before);

            assert!(visible.proposals.get(&ANONYMOUS, created)?.is_some());
            proposal_service(&harness, &all_policies(&harness)).reconcile_applying()?;
            assert_eq!(status(&harness, created)?, Some(ProposalStatus::Pending));
            let rejected = visible
                .proposals
                .reject(&ANONYMOUS, created, Some("configured"))?;
            assert!(
                matches!(rejected, RejectOutcome::Rejected { .. }),
                "{rejected:?}"
            );
            drop((visible, missing));
            harness.close()
        },
    )
}

// An approved edit must land in the root it was approved for. A proposal decides its root at propose time, shows that
// root to the admin, and gates on it. Under per-root identity the same frontmatter `id:` may be live in several roots
// at once, so an id-addressed apply is not following a page, it is choosing among candidates, and it can choose a
// different repository than the one the admin reviewed. `base_hash` would not stop it: two checkouts of one repo (the
// routine case that makes duplicate ids common in the first place) hold byte-identical files, so the CAS matches.
// `SaveRequest::expected_root` pins it. The id still picks the path, so an in-root move still applies, but it can no
// longer pick the root.

const PIN_PATH: &str = "guides/deploy.md";
const PIN_PAGE_ID: &str = "01900000-0000-7000-8000-0000000000e1";

/// The two-checkouts-of-one-repo corpus: byte-identical files carrying the same frontmatter id.
fn deploy_body(text: &str) -> String {
    format!("---\nid: {PIN_PAGE_ID}\ntitle: Deploy\n---\n\n# Deploy\n\n{text}\n")
}

fn mirror_root() -> TestResult<RootName> {
    Ok(RootName::require("mirror")?)
}

/// `docs` (rank 0) over `main` and `mirror` over its own tree, each scanned through its own local store.
fn two_root_harness(main: &Path, mirror: &Path) -> TestResult<IndexHarness> {
    let registry = Arc::new(RootRegistry::of(vec![
        local_root("docs", main, true)?,
        local_root("mirror", mirror, true)?,
    ])?);
    let mirror_name = mirror_root()?;
    let sources = vec![
        IndexBuilderSource::new(
            registry.primary().clone(),
            Arc::new(LocalContentStore::new(main.to_owned())?.with_root_name(RootName::PRIMARY)),
            Arc::new(NoOpHistoryProvider),
        ),
        IndexBuilderSource::new(
            registry
                .by_name(&mirror_name)
                .ok_or("the mirror root is registered")?
                .clone(),
            Arc::new(LocalContentStore::new(mirror.to_owned())?.with_root_name(mirror_name)),
            Arc::new(NoOpHistoryProvider),
        ),
    ];
    IndexHarness::with_options(
        main,
        IndexHarnessOptions {
            root_registry: Some(registry),
            sources: Some(sources),
            ..IndexHarnessOptions::default()
        },
    )
}

/// The mutation guard alone, in open mode, over the harness's own resolver and policies.
fn pinning_mutator(harness: &IndexHarness) -> GuardedMutatingFacade {
    GuardedMutatingFacade::new(GuardedMutatingFacadePorts {
        policy: Arc::new(PolicyService::new(
            harness.role_repository.clone(),
            harness.api_token_repository.clone(),
            harness.audit_repository.clone(),
            Arc::new(UuidV7IdProvider),
            Arc::new(SystemClock),
            false,
            |_| true,
        )),
        write_pipeline: Arc::new(harness.write_pipeline(None, None, None)),
        index_builder: harness.builder.clone(),
        stores: root_stores(harness),
        availability: harness.availability.clone(),
        resolver: harness.resolver.clone(),
        absence: harness.absence.clone(),
        proposals: Box::new(|| None),
        agent_direct_commit_globs: Vec::new(),
        proposal_labeler: None,
        policies: harness.policies.clone(),
    })
}

fn admin() -> Principal {
    Principal::Human(Human {
        issuer: "builtin".to_owned(),
        external_id: "admin".to_owned(),
    })
}

#[test]
fn an_approved_edit_lands_in_the_root_it_was_filed_against_even_when_another_root_now_shares_the_page_id()
-> TestResult {
    let main = tempfile::Builder::new()
        .prefix("pb-apply-pin-main")
        .tempdir()?;
    let mirror = tempfile::Builder::new()
        .prefix("pb-apply-pin-mirror")
        .tempdir()?;
    // `mirror` is where the proposal was filed: it owns the id, and main has no such page yet.
    write_page(mirror.path(), PIN_PATH, &deploy_body("original."))?;
    let harness = two_root_harness(main.path(), mirror.path())?;
    harness.builder.rebuild()?;
    let mirror_name = mirror_root()?;
    let page_id = PageId::require(PIN_PAGE_ID)?;
    let proposed = harness
        .builder
        .current()
        .by_path()
        .get(&RootedPath {
            root: mirror_name.clone(),
            path: TreePath::require(PIN_PATH)?,
        })
        .map(|page| page.id);
    assert_eq!(proposed, Some(page_id));

    // The same repo gets checked out into `main` too. Per-root identity: main takes nothing from mirror, it holds its
    // own page with the same id, and mirror keeps its page and its proposal target.
    write_page(main.path(), PIN_PATH, &deploy_body("original."))?;
    harness.builder.rebuild()?;
    let snapshot = harness.builder.current();
    for root in [RootName::PRIMARY, mirror_name.clone()] {
        let holder = snapshot
            .page_at(&RootedPageId {
                root: root.clone(),
                id: page_id,
            })
            .map(|page| page.root.clone());
        assert_eq!(
            holder,
            Some(root),
            "both roots now hold the id under per-root identity; mirror still owns the page its proposal named"
        );
    }

    let mutate = pinning_mutator(&harness);
    // The apply, exactly as the guarded proposal facade drives it: the row's page_id and base_hash, pinned to the
    // row's root. base_hash matches main's file too, because the two checkouts are byte-identical, so the CAS is no
    // defense here; only the pin is.
    let result = mutate.save(
        &admin(),
        SaveRequest {
            page_id,
            base_hash: CitationFactory.content_hash(deploy_body("original.").as_bytes()),
            bytes: deploy_body("approved edit.").into_bytes(),
            expected_root: Some(mirror_name),
            author: None,
            committer: None,
            origin: WriteOrigin::ProposalApply,
        },
    )?;

    let mirror_bytes = fs::read_to_string(mirror.path().join(PIN_PATH))?;
    assert!(
        matches!(result, SaveResult::Written(_)) && mirror_bytes.contains("approved edit."),
        "the pin resolves to mirror (its own page survives per-root), so the approved edit lands there: \
         {result:?}, mirror holds {mirror_bytes:?}"
    );
    let main_bytes = fs::read_to_string(main.path().join(PIN_PATH))?;
    assert!(
        main_bytes.contains("original."),
        "and not into main, the repository nobody reviewed; the pin never follows the id across roots: \
         main holds {main_bytes:?}"
    );
    drop(mutate);
    harness.close()
}

#[test]
fn the_pin_does_not_disturb_a_same_root_apply_the_edit_still_lands_where_it_was_approved()
-> TestResult {
    let main = tempfile::Builder::new()
        .prefix("pb-apply-pin-main")
        .tempdir()?;
    let mirror = tempfile::Builder::new()
        .prefix("pb-apply-pin-mirror")
        .tempdir()?;
    write_page(mirror.path(), PIN_PATH, &deploy_body("original."))?;
    let harness = two_root_harness(main.path(), mirror.path())?;
    harness.builder.rebuild()?;
    let mirror_name = mirror_root()?;
    let target = harness
        .builder
        .current()
        .by_path()
        .get(&RootedPath {
            root: mirror_name.clone(),
            path: TreePath::require(PIN_PATH)?,
        })
        .cloned()
        .ok_or("the mirror page is indexed")?;

    let mutate = pinning_mutator(&harness);
    let result = mutate.save(
        &admin(),
        SaveRequest {
            page_id: target.id,
            base_hash: target.content_hash.clone(),
            bytes: deploy_body("approved edit.").into_bytes(),
            expected_root: Some(mirror_name),
            author: None,
            committer: None,
            origin: WriteOrigin::ProposalApply,
        },
    )?;

    assert!(matches!(result, SaveResult::Written(_)), "{result:?}");
    assert!(fs::read_to_string(mirror.path().join(PIN_PATH))?.contains("approved edit."));
    drop(mutate);
    harness.close()
}
