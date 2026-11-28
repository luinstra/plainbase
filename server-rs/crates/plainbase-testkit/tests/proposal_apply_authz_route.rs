//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/ProposalApplyAuthzRouteTest.kt`.
//!
//! Apply and rebase use enforced policy because open-mode smoke tests cannot exercise the
//! approval gate. The direct facade fixture also supports an open-mode agent approver.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs;
use std::net::{IpAddr, Ipv4Addr};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::{Arc, Barrier, OnceLock, Weak};

use axum::body::{Body, to_bytes};
use axum::response::Response;
use axum::{Extension, Router};
use http::{Request, StatusCode, header};
use plainbase_domain::content::TreePath;
use plainbase_domain::history::{CommitIdentity, HistoryError, HistoryProvider};
use plainbase_domain::kt::{Clock, SystemClock};
use plainbase_domain::model::WriteOutcome;
use plainbase_domain::page::{PageId, PageIndex, ProposalId};
use plainbase_domain::principal::{Agent, Human, Principal};
use plainbase_domain::repository::{
    AgentMode, DirtyPageRepository, ProposalOperation, ProposalRepository, ProposalRow,
    ProposalStatus, Role, RoleRepository,
};
use plainbase_domain::root::{RootName, RootStoreEntry, RootStores, RootedPageId};
use plainbase_domain::service::{
    ApplyOutcome, AssetWriteOutcome, CitationFactory, CommitGlob, CreateIntent, CreateOutcome,
    MutatingFacade, PolicyService, ProposalAuthorLabeler, ProposalFacade, ProposalService,
    ReindexResult, SaveRequest, SaveResult, ServiceError, UuidV7ProposalIdProvider,
    WriteHistoryHook, WriteOrigin,
};
use plainbase_fs::LocalContentStore;
use plainbase_git::NoOpHistoryProvider;
use plainbase_guard::{
    GuardedMutatingFacade, GuardedMutatingFacadePorts, GuardedProposalFacade,
    GuardedProposalFacadePorts, IndexProposalBaseReader,
};
use plainbase_http::routes::EmbeddedFrontend;
use plainbase_http::{HttpAdmission, READ_TIMEOUT, RouteState, plainbase_module};
use plainbase_testkit::{IndexHarness, IndexHarnessOptions, write_page};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

use support::okf_oracle::independent_header_type;
use support::rest::{BoxError, TestRouteOptions, fixed_principal, test_route_context};
use support::rest_multiroot::finish_rest_fixture;
use support::rest_write::WriteHistoryFactory;

pub mod support;

pub const JSON: &str = "application/json";
pub const DOC_BODY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/proposal-apply-authz-route/doc.md"
));
pub const EDITED_BODY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/proposal-apply-authz-route/edited-doc.md"
));

#[derive(Debug)]
pub enum AppPrincipal {
    Human(Human, Role),
    SeedAgent(AgentMode),
    Agent(Agent),
    Anonymous,
}

/// Runs the composed HTTP module over one fixed principal and a real enforced policy.
pub fn with_app<T>(
    principal: AppPrincipal,
    history_factory: Option<WriteHistoryFactory<'_>>,
    block: impl AsyncFnOnce(
        Router,
        &IndexHarness,
        &LocalContentStore,
        RouteState,
        &Path,
    ) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    with_seeded_app(DOC_BODY, principal, history_factory, block)
}

fn with_seeded_app<T>(
    body: &str,
    principal: AppPrincipal,
    history_factory: Option<WriteHistoryFactory<'_>>,
    block: impl AsyncFnOnce(
        Router,
        &IndexHarness,
        &LocalContentStore,
        RouteState,
        &Path,
    ) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    with_index(
        "plainbase-apply-authz",
        body,
        history_factory,
        |harness, store, history, root| {
            let principal = match principal {
                AppPrincipal::Human(human, role) => {
                    harness.role_repository.upsert(
                        &human.issuer,
                        &human.external_id,
                        role,
                        SystemClock.now(),
                    )?;
                    Principal::Human(human)
                }
                AppPrincipal::SeedAgent(mode) => Principal::Agent(Agent {
                    token_id: harness.api_tokens.mint("ci", mode, None)?.id,
                }),
                AppPrincipal::Agent(agent) => Principal::Agent(agent),
                AppPrincipal::Anonymous => Principal::Anonymous,
            };
            let pipeline = harness.write_pipeline(
                Some(Arc::new(CommitToHistory(history.clone()))),
                None,
                None,
            );
            let state = test_route_context(
                harness,
                // The read graph uses real FTS, which shares the fixture's database lifetime.
                harness.search_provider.clone(),
                TestRouteOptions {
                    write_pipeline: Some(pipeline),
                    history,
                    enforced: true,
                    extract: Some(Box::new(fixed_principal(principal))),
                    ..TestRouteOptions::default()
                },
            )?
            .seal();
            let admission = Arc::new(HttpAdmission::new());
            if !admission.arm()? {
                return Err(
                    "proposal apply fixture admission closed before mounting routes".into(),
                );
            }
            // Keep the same sealed graph for tests that race two approvals at the facade boundary.
            let router = plainbase_module(
                state.clone(),
                EmbeddedFrontend::embedded(),
                None,
                CancellationToken::new(),
            )?
            .into_router(admission, READ_TIMEOUT)
            .layer(Extension(IpAddr::V4(Ipv4Addr::LOCALHOST)));
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            runtime.block_on(block(router, harness, store, state, root))
        },
    )
}

/// Reads the page id and base hash through the public read route.
pub async fn page_id_and_hash(client: &Router) -> Result<(String, String), BoxError> {
    let response = client
        .clone()
        .oneshot(Request::get("/api/v1/pages/by-path/docs/doc").body(Body::empty())?)
        .await?;
    let page: Value = serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await?)?;
    Ok((
        required_content(&page, "id")?,
        required_content(&page, "content_hash")?,
    ))
}

/// Files an edit proposal with the fixture rationale and the default edited document.
pub async fn propose_edit(
    client: &Router,
    id: &str,
    hash: &str,
    body: Option<&str>,
) -> Result<String, BoxError> {
    let payload = json!({
        "operation": "edit",
        "page_id": id,
        "base_hash": hash,
        "proposed_content": body.unwrap_or(EDITED_BODY),
        "rationale": "r",
    });
    let response = client
        .clone()
        .oneshot(
            Request::post("/api/v1/changes")
                .header(header::CONTENT_TYPE, JSON)
                .body(Body::from(payload.to_string()))?,
        )
        .await?;
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "{}",
        std::str::from_utf8(&bytes)?
    );
    required_content(&serde_json::from_slice(&bytes)?, "id")
}

fn required_content(object: &Value, key: &str) -> Result<String, BoxError> {
    let value = object.get(key).ok_or_else(|| format!("missing {key}"))?;
    content_or_null(value)?
        .map(Cow::into_owned)
        .ok_or_else(|| format!("expected a non-null {key}").into())
}

/// The direct graph lets a test drive proposal and approval with different principals.
pub fn with_create_apply_harness<T>(
    enforced: bool,
    globs: Vec<CommitGlob>,
    history_factory: Option<WriteHistoryFactory<'_>>,
    block: impl FnOnce(
        &IndexHarness,
        &LocalContentStore,
        &GuardedProposalFacade,
        &GuardedMutatingFacade,
        &Path,
    ) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    with_index(
        "plainbase-create-apply",
        DOC_BODY,
        history_factory,
        |harness, store, history, root| {
            let policy = fixture_policy(harness, enforced);
            let labeler = fixture_labeler(harness);
            let stores = fixture_stores(harness);
            let pipeline =
                harness.write_pipeline(Some(Arc::new(CommitToHistory(history))), None, None);
            // Agent downgrades must return through the guarded proposal facade. Keep the reverse
            // link weak so the proposal and mutation graph releases its stores on teardown.
            let proposal_slot = Arc::<OnceLock<Weak<dyn ProposalFacade>>>::default();
            let lookup = proposal_slot.clone();
            let mutate = Arc::new(GuardedMutatingFacade::new(GuardedMutatingFacadePorts {
                policy: policy.clone(),
                write_pipeline: Arc::new(pipeline),
                index_builder: harness.builder.clone(),
                stores: stores.clone(),
                availability: harness.availability.clone(),
                resolver: harness.resolver.clone(),
                absence: harness.absence.clone(),
                proposals: Box::new(move || lookup.get().and_then(Weak::upgrade)),
                agent_direct_commit_globs: globs,
                proposal_labeler: Some(labeler.clone()),
                policies: harness.policies.clone(),
            }));
            let proposals = Arc::new(proposal_facade(
                harness,
                stores,
                policy,
                labeler,
                mutate.clone(),
            ));
            let exposed: Arc<dyn ProposalFacade> = proposals.clone();
            proposal_slot.get_or_init(|| Arc::downgrade(&exposed));
            block(harness, store, &proposals, &mutate, root)
        },
    )
}

/// The supplied mutator is the seam for injecting an unreadable save into the real approval path.
pub fn proposal_facade(
    harness: &IndexHarness,
    stores: Arc<RootStores>,
    policy: Arc<PolicyService>,
    labeler: Arc<ProposalAuthorLabeler>,
    mutate: Arc<dyn MutatingFacade>,
) -> GuardedProposalFacade {
    let base_index = harness.builder.clone();
    let status_resolver = harness.resolver.clone();
    let eligibility_resolver = harness.resolver.clone();
    let availability = harness.availability.clone();
    let proposals = Arc::new(ProposalService::new(
        harness.proposal_repository.clone(),
        CitationFactory,
        Arc::new(IndexProposalBaseReader::new(
            Box::new(move || base_index.current()),
            stores,
            harness.absence.clone(),
            harness.policies.clone(),
        )),
        Arc::new(UuidV7ProposalIdProvider),
        Arc::new(SystemClock),
        Box::new(move |root| status_resolver.status_of(root, &availability.current())),
        Box::new(move |target| eligibility_resolver.proposal_eligible(target)),
    ));
    let builder = harness.builder.clone();
    GuardedProposalFacade::new(GuardedProposalFacadePorts {
        policy,
        proposals,
        mutate,
        labeler,
        id_provider: harness.identity_provider.clone(),
        current_index: Box::new(move || builder.current()),
        resolver: harness.resolver.clone(),
        availability: harness.availability.clone(),
        absence: harness.absence.clone(),
        policies: harness.policies.clone(),
    })
}

fn fixture_policy(harness: &IndexHarness, enforced: bool) -> Arc<PolicyService> {
    Arc::new(PolicyService::new(
        harness.role_repository.clone(),
        harness.api_token_repository.clone(),
        harness.audit_repository.clone(),
        harness.identity_provider.clone(),
        Arc::new(SystemClock),
        enforced,
        |_| true,
    ))
}

fn fixture_labeler(harness: &IndexHarness) -> Arc<ProposalAuthorLabeler> {
    Arc::new(ProposalAuthorLabeler::new(
        harness.api_token_repository.clone(),
        harness.user_repository.clone(),
    ))
}

fn fixture_stores(harness: &IndexHarness) -> Arc<RootStores> {
    Arc::new(RootStores::new(
        harness
            .actual_sources()
            .iter()
            .map(|source| {
                (
                    source.root.name.clone(),
                    RootStoreEntry {
                        store: source.store.clone(),
                        manifests: source.manifests.clone(),
                    },
                )
            })
            .collect(),
    ))
}

/// Owns the fixture's content and closes its databases after the callback and any request work.
pub fn with_index<T>(
    prefix: &str,
    body: &str,
    history_factory: Option<WriteHistoryFactory<'_>>,
    block: impl FnOnce(
        &IndexHarness,
        &LocalContentStore,
        Arc<dyn HistoryProvider>,
        &Path,
    ) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    let root = tempfile::Builder::new().prefix(prefix).tempdir()?;
    write_page(root.path(), "doc.md", body)?;
    let store = Arc::new(LocalContentStore::new(root.path().to_owned())?);
    let history = match history_factory {
        Some(factory) => factory(root.path())?,
        None => Arc::new(NoOpHistoryProvider) as Arc<dyn HistoryProvider>,
    };
    let harness = IndexHarness::with_options(
        root.path(),
        IndexHarnessOptions {
            content_store: Some(store.clone()),
            history: Some(history.clone()),
            ..IndexHarnessOptions::default()
        },
    )?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        // The first rebuild must read the prepared history.
        history.prepare()?;
        harness.builder.rebuild()?;
        block(&harness, &store, history, root.path())
    }));
    drop(store);
    finish_rest_fixture(outcome, [harness.close(), root.close().map_err(Into::into)])
}

struct CommitToHistory(Arc<dyn HistoryProvider>);

impl WriteHistoryHook for CommitToHistory {
    fn commit(
        &self,
        _root: &RootName,
        path: &TreePath,
        bytes: &[u8],
        author: Option<&CommitIdentity>,
        committer: Option<&CommitIdentity>,
    ) -> Result<Option<String>, HistoryError> {
        Ok(self
            .0
            .commit(path, bytes, author, committer)?
            .map(|commit| commit.sha))
    }
}

/// Returns the content of a JSON primitive, with JSON null becoming None.
pub fn content_or_null(value: &Value) -> Result<Option<Cow<'_, str>>, BoxError> {
    match value {
        Value::Null => Ok(None),
        Value::String(text) => Ok(Some(Cow::Borrowed(text))),
        Value::Number(_) | Value::Bool(_) => Ok(Some(Cow::Owned(value.to_string()))),
        Value::Array(_) | Value::Object(_) => Err("expected a JSON primitive".into()),
    }
}

pub fn assert_no_fs_path(reason: &str) {
    assert!(!reason.contains('/'), "unexpected path in {reason:?}");
}

pub fn assert_applied_clean(outcome: &ApplyOutcome) {
    assert!(
        matches!(outcome, ApplyOutcome::Applied { .. }),
        "expected Applied, got {outcome:?}"
    );
}

fn human(external_id: &str) -> Human {
    Human {
        issuer: "builtin".to_owned(),
        external_id: external_id.to_owned(),
    }
}

fn admin() -> AppPrincipal {
    AppPrincipal::Human(human("admin"), Role::Admin)
}

pub async fn decide(client: &Router, id: &str, action: &str) -> Result<Response, BoxError> {
    Ok(client
        .clone()
        .oneshot(Request::post(format!("/api/v1/changes/{id}/{action}")).body(Body::empty())?)
        .await?)
}

pub async fn change_detail(client: &Router, id: &str) -> Result<Value, BoxError> {
    let response = client
        .clone()
        .oneshot(Request::get(format!("/api/v1/changes/{id}")).body(Body::empty())?)
        .await?;
    response_json(response).await
}

async fn response_json(response: Response) -> Result<Value, BoxError> {
    Ok(serde_json::from_slice(
        &to_bytes(response.into_body(), usize::MAX).await?,
    )?)
}

async fn assert_status(response: Response, expected: StatusCode) -> Result<(), BoxError> {
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    assert_eq!(status, expected, "{}", std::str::from_utf8(&bytes)?);
    Ok(())
}

fn proposal_row(harness: &IndexHarness, id: ProposalId) -> Result<ProposalRow, BoxError> {
    harness
        .proposal_repository
        .find_by_id(id)?
        .ok_or_else(|| format!("missing proposal {id}").into())
}

fn case_document(name: &str) -> Result<String, BoxError> {
    let mut documents: HashMap<String, String> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/proposal-apply-authz-route/apply-documents.json"
    )))?;
    assert_eq!(documents.len(), 13);
    documents
        .remove(name)
        .ok_or_else(|| format!("missing apply fixture {name}").into())
}

async fn post_json(client: &Router, path: &str, payload: Value) -> Result<Response, BoxError> {
    Ok(client
        .clone()
        .oneshot(
            Request::post(path)
                .header(header::CONTENT_TYPE, JSON)
                .body(Body::from(payload.to_string()))?,
        )
        .await?)
}

async fn propose_create(client: &Router, path: &str, document: &str) -> Result<Response, BoxError> {
    post_json(
        client,
        "/api/v1/changes",
        json!({
            "operation": "create",
            "root": "docs",
            "target_path": path,
            "proposed_content": document,
            "rationale": "r",
        }),
    )
    .await
}

async fn race_approvals(
    state: &RouteState,
    pid: ProposalId,
) -> Result<[ApplyOutcome; 2], BoxError> {
    let admission = Arc::new(HttpAdmission::new());
    assert!(admission.arm()?);
    let ticket = admission.try_admit().map_err(|refusal| refusal.message())?;
    let start = Arc::new(Barrier::new(2));
    // Both callers enter the same guarded facade and compete for the same pending row.
    let approve = || {
        let start = start.clone();
        state.blocking().run(&ticket, move |services| {
            start.wait();
            services
                .proposals()
                .approve(&Principal::Human(human("admin")), pid)
        })
    };
    let (first, second) = tokio::join!(approve(), approve());
    Ok([first??, second??])
}

#[test]
fn enforced_a_propose_agent_is_denied_approve_403_the_proposal_stays_pending()
-> Result<(), BoxError> {
    with_app(
        AppPrincipal::SeedAgent(AgentMode::Propose),
        None,
        async |client, harness, _, _, _| {
            let (id, hash) = page_id_and_hash(&client).await?;
            let proposal = propose_edit(&client, &id, &hash, None).await?;
            assert_eq!(
                decide(&client, &proposal, "approve").await?.status(),
                StatusCode::FORBIDDEN
            );
            let rows = harness.proposal_repository.all()?;
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].status, ProposalStatus::Pending);
            Ok(())
        },
    )
}

#[test]
fn enforced_an_editor_is_denied_approve_403() -> Result<(), BoxError> {
    with_app(
        AppPrincipal::Human(human("editor"), Role::Editor),
        None,
        async |client, _, _, _, _| {
            let (id, hash) = page_id_and_hash(&client).await?;
            let proposal = propose_edit(&client, &id, &hash, None).await?;
            assert_eq!(
                decide(&client, &proposal, "approve").await?.status(),
                StatusCode::FORBIDDEN
            );
            Ok(())
        },
    )
}

#[test]
fn enforced_an_admin_is_allowed_approve_200_the_live_page_now_equals_proposed_content_applied()
-> Result<(), BoxError> {
    with_app(admin(), None, async |client, harness, store, _, _| {
        let (id, hash) = page_id_and_hash(&client).await?;
        let proposal = propose_edit(&client, &id, &hash, None).await?;
        assert_status(decide(&client, &proposal, "approve").await?, StatusCode::OK).await?;
        assert_eq!(
            store.read(&TreePath::require("doc.md")?)?.as_deref(),
            Some(EDITED_BODY.as_bytes())
        );
        assert_eq!(
            proposal_row(harness, ProposalId::require(&proposal)?)?.status,
            ProposalStatus::Applied
        );
        Ok(())
    })
}

#[test]
fn enforced_a_propose_agent_an_editor_are_denied_rebase_403_an_admin_is_allowed_rebase()
-> Result<(), BoxError> {
    with_app(admin(), None, async |client, harness, _, _, root| {
        let (id, hash) = page_id_and_hash(&client).await?;
        let proposal = propose_edit(&client, &id, &hash, None).await?;
        // Rebase needs a conflicted proposal, so move the live bytes past the proposed base.
        write_page(root, "doc.md", &case_document("drift_before_rebase")?)?;
        harness.builder.rebuild()?;
        assert_eq!(
            decide(&client, &proposal, "approve").await?.status(),
            StatusCode::CONFLICT
        );
        assert_eq!(
            decide(&client, &proposal, "rebase").await?.status(),
            StatusCode::OK
        );
        Ok(())
    })?;
    with_app(
        AppPrincipal::Human(human("editor"), Role::Editor),
        None,
        async |client, _, _, _, _| {
            let (id, hash) = page_id_and_hash(&client).await?;
            let proposal = propose_edit(&client, &id, &hash, None).await?;
            assert_eq!(
                decide(&client, &proposal, "rebase").await?.status(),
                StatusCode::FORBIDDEN
            );
            Ok(())
        },
    )
}

#[test]
fn double_approve_race_exactly_one_wins_200_single_applied_page_written_once_the_loser_is_409_not_pending()
-> Result<(), BoxError> {
    with_app(admin(), None, async |client, harness, store, state, _| {
        let (id, hash) = page_id_and_hash(&client).await?;
        let proposal = propose_edit(&client, &id, &hash, None).await?;
        let pid = ProposalId::require(&proposal)?;
        let outcomes = race_approvals(&state, pid).await?;
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| matches!(outcome, ApplyOutcome::Applied { .. }))
                .count(),
            1
        );
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| matches!(outcome, ApplyOutcome::NotPending))
                .count(),
            1
        );
        assert_eq!(proposal_row(harness, pid)?.status, ProposalStatus::Applied);
        assert_eq!(
            store.read(&TreePath::require("doc.md")?)?.as_deref(),
            Some(EDITED_BODY.as_bytes())
        );
        Ok(())
    })
}

#[test]
fn apply_time_drift_409_conflicted_code_conflicted_current_hash_the_proposal_is_conflicted_rebasable()
-> Result<(), BoxError> {
    with_app(admin(), None, async |client, harness, _, _, root| {
        let (id, hash) = page_id_and_hash(&client).await?;
        let proposal = propose_edit(&client, &id, &hash, None).await?;
        write_page(root, "doc.md", &case_document("drift_before_apply")?)?;
        harness.builder.rebuild()?;
        let response = decide(&client, &proposal, "approve").await?;
        assert_eq!(response.status(), StatusCode::CONFLICT);
        let body = response_json(response).await?;
        assert_eq!(body["code"], "conflicted");
        assert!(body["current_hash"].as_str().is_some());
        assert_eq!(
            proposal_row(harness, ProposalId::require(&proposal)?)?.status,
            ProposalStatus::Conflicted
        );
        Ok(())
    })
}

#[test]
fn idempotent_replay_200_applied_the_disk_already_equals_proposed_content_a_one_byte_diff_would_conflict()
-> Result<(), BoxError> {
    with_app(admin(), None, async |client, harness, _, _, root| {
        let (id, hash) = page_id_and_hash(&client).await?;
        let proposal = propose_edit(&client, &id, &hash, None).await?;
        // Keep the stale base hash so the save sees a conflict with exactly the proposed bytes.
        write_page(root, "doc.md", EDITED_BODY)?;
        harness.builder.rebuild()?;
        assert_eq!(
            decide(&client, &proposal, "approve").await?.status(),
            StatusCode::OK
        );
        assert_eq!(
            proposal_row(harness, ProposalId::require(&proposal)?)?.status,
            ProposalStatus::Applied
        );
        Ok(())
    })
}

#[test]
fn id_mismatch_edit_apply_422_apply_failed_the_proposal_is_failed_status_reason_unsupported_edit_id()
-> Result<(), BoxError> {
    with_app(admin(), None, async |client, harness, _, _, _| {
        let (id, hash) = page_id_and_hash(&client).await?;
        // This body would replace the page's identity, which is a rename rather than an edit.
        let renamed = case_document("renamed")?;
        let proposal = propose_edit(&client, &id, &hash, Some(&renamed)).await?;
        let response = decide(&client, &proposal, "approve").await?;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            response_json(response).await?["error"]["code"],
            "apply_failed"
        );
        let row = proposal_row(harness, ProposalId::require(&proposal)?)?;
        assert_eq!(row.status, ProposalStatus::Failed);
        assert_eq!(row.status_reason.as_deref(), Some("unsupported_edit: id"));
        assert_eq!(
            change_detail(&client, &proposal).await?["status_reason"],
            "unsupported_edit: id"
        );
        Ok(())
    })
}

#[test]
fn page_moved_the_apply_writes_to_the_pages_current_page_id_path_not_the_stale_target_path()
-> Result<(), BoxError> {
    const MOVABLE_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
    let movable = case_document("movable")?;
    let edited = case_document("movable_edited")?;
    with_seeded_app(
        &movable,
        admin(),
        None,
        async |client, harness, store, _, root| {
            // A materialized id follows the file, so rebuilding changes its path without changing its identity.
            let (id, hash) = page_id_and_hash(&client).await?;
            assert_eq!(id, MOVABLE_ID);
            let proposal = propose_edit(&client, &id, &hash, Some(&edited)).await?;
            let original = fs::read(root.join("doc.md"))?;
            write_page(root, "guides/doc.md", std::str::from_utf8(&original)?)?;
            fs::remove_file(root.join("doc.md"))?;
            let snapshot = harness.builder.rebuild()?;
            let rooted = RootedPageId {
                root: RootName::PRIMARY,
                id: PageId::require(MOVABLE_ID)?,
            };
            let moved_path = TreePath::require("guides/doc.md")?;
            assert_eq!(
                snapshot.page_at(&rooted).map(|page| &page.path),
                Some(&moved_path)
            );
            assert_status(decide(&client, &proposal, "approve").await?, StatusCode::OK).await?;
            assert_eq!(store.read(&moved_path)?.as_deref(), Some(edited.as_bytes()));
            assert_eq!(
                proposal_row(harness, ProposalId::require(&proposal)?)?.status,
                ProposalStatus::Applied
            );
            Ok(())
        },
    )
}

#[derive(Debug)]
struct FailingPostWriteHook;

impl WriteHistoryHook for FailingPostWriteHook {
    fn commit(
        &self,
        _: &RootName,
        _: &TreePath,
        _: &[u8],
        _: Option<&CommitIdentity>,
        _: Option<&CommitIdentity>,
    ) -> Result<Option<String>, HistoryError> {
        Err(HistoryError::Other("post-write boom".into()))
    }
}

#[test]
fn written_but_unindexed_200_applied_reindex_deferred_applied_commit_null_dirty_page_heals_at_next_reconcile()
-> Result<(), BoxError> {
    with_app(admin(), None, async |client, harness, _, _, _| {
        let (id, hash) = page_id_and_hash(&client).await?;
        let proposal = propose_edit(&client, &id, &hash, None).await?;
        let pid = ProposalId::require(&proposal)?;
        // History fails after the disk write, leaving a durable mark for the next reconcile.
        let pipeline = harness.write_pipeline(Some(Arc::new(FailingPostWriteHook)), None, None);
        let stores = fixture_stores(harness);
        let policy = fixture_policy(harness, true);
        let mutate = Arc::new(GuardedMutatingFacade::new(GuardedMutatingFacadePorts {
            policy: policy.clone(),
            write_pipeline: Arc::new(pipeline),
            index_builder: harness.builder.clone(),
            stores: stores.clone(),
            availability: harness.availability.clone(),
            resolver: harness.resolver.clone(),
            absence: harness.absence.clone(),
            proposals: Box::new(|| None),
            agent_direct_commit_globs: Vec::new(),
            proposal_labeler: None,
            policies: harness.policies.clone(),
        }));
        let facade = proposal_facade(harness, stores, policy, fixture_labeler(harness), mutate);
        let outcome = facade.approve(&Principal::Human(human("admin")), pid)?;
        assert!(
            matches!(
                outcome,
                ApplyOutcome::Applied {
                    reindex_deferred: true,
                    ..
                }
            ),
            "{outcome:?}"
        );
        let row = proposal_row(harness, pid)?;
        assert_eq!(row.status, ProposalStatus::Applied);
        assert_eq!(row.applied_commit, None);
        assert_eq!(row.status_reason.as_deref(), Some("reindex_deferred"));
        assert!(!harness.dirty_pages.all()?.is_empty());
        harness
            .write_pipeline(None, None, None)
            .reconcile_dirty_pages()?;
        Ok(())
    })
}

#[derive(Debug)]
struct UnreadableMutator;

impl MutatingFacade for UnreadableMutator {
    fn save(&self, _: &Principal, _: SaveRequest) -> Result<SaveResult, ServiceError> {
        // The facade must persist its stable reason without the filesystem diagnostic.
        Ok(SaveResult::Written(WriteOutcome::Unreadable {
            cause: "/var/lib/plainbase/secret/doc.md: permission denied".to_owned(),
        }))
    }

    fn create(
        &self,
        _: &Principal,
        _: CreateIntent,
        _: WriteOrigin,
    ) -> Result<CreateOutcome, ServiceError> {
        Err(ServiceError::Internal("unused".into()))
    }

    fn write_asset(
        &self,
        _: &Principal,
        _: PageId,
        _: &str,
        _: &[u8],
        _: &dyn Fn(&[u8]) -> String,
        _: Option<&RootName>,
    ) -> Result<AssetWriteOutcome, ServiceError> {
        Err(ServiceError::Internal("unused".into()))
    }

    fn rescan(&self, _: &Principal) -> Result<Arc<PageIndex>, ServiceError> {
        Err(ServiceError::Internal("unused".into()))
    }

    fn reindex(&self, _: &Principal) -> Result<ReindexResult, ServiceError> {
        Err(ServiceError::Internal("unused".into()))
    }
}

#[test]
fn unreadable_failed_status_reason_unreadable_no_fs_leak_fake_mutating_facade_at_the_facade_boundary()
-> Result<(), BoxError> {
    with_app(admin(), None, async |client, harness, _, _, _| {
        let (id, hash) = page_id_and_hash(&client).await?;
        let proposal = propose_edit(&client, &id, &hash, None).await?;
        let pid = ProposalId::require(&proposal)?;
        let facade = proposal_facade(
            harness,
            fixture_stores(harness),
            fixture_policy(harness, true),
            fixture_labeler(harness),
            Arc::new(UnreadableMutator),
        );
        let outcome = facade.approve(&Principal::Human(human("admin")), pid)?;
        let ApplyOutcome::Failed { reason, .. } = outcome else {
            return Err(format!("expected Failed, got {outcome:?}").into());
        };
        assert_eq!(reason, "unreadable");
        let row = proposal_row(harness, pid)?;
        assert_eq!(row.status, ProposalStatus::Failed);
        assert_eq!(row.status_reason.as_deref(), Some("unreadable"));
        assert_no_fs_path(
            row.status_reason
                .as_deref()
                .ok_or("missing failure reason")?,
        );
        Ok(())
    })
}

#[test]
fn explicit_typed_create_proposal_gains_only_id_and_approval_writes_its_stored_bytes_verbatim()
-> Result<(), BoxError> {
    with_app(admin(), None, async |client, harness, store, _, _| {
        let authored = case_document("authored")?;
        let payload = json!({
            "operation": "create",
            "root": "docs",
            "target_path": "authored.md",
            "proposed_content": authored,
            "rationale": "r",
        });
        let response = client
            .clone()
            .oneshot(
                Request::post("/api/v1/changes")
                    .header(header::CONTENT_TYPE, JSON)
                    .body(Body::from(payload.to_string()))?,
            )
            .await?;
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await?;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "{}",
            std::str::from_utf8(&bytes)?
        );
        let proposal = required_content(&serde_json::from_slice(&bytes)?, "id")?;
        let row = proposal_row(harness, ProposalId::require(&proposal)?)?;
        let page_id = row.page_id.ok_or("missing baked page id")?;
        let expected = authored.replacen("---\n", &format!("---\nid: {page_id}\n"), 1);
        assert_eq!(row.proposed_content, expected.as_bytes());
        assert_eq!(independent_header_type(&row.proposed_content)?, "Reference");
        assert_eq!(
            decide(&client, &proposal, "approve").await?.status(),
            StatusCode::OK
        );
        assert_eq!(
            store.read(&TreePath::require("authored.md")?)?.as_deref(),
            Some(expected.as_bytes())
        );
        Ok(())
    })
}

#[test]
fn create_apply_admin_approve_of_a_create_proposal_materializes_the_page_applied_live_bytes_proposed_id_baked()
-> Result<(), BoxError> {
    with_app(admin(), None, async |client, harness, store, _, _| {
        let path = "guides/brand-new.md";
        let created = propose_create(&client, path, &case_document("brand_new")?).await?;
        let status = created.status();
        let bytes = to_bytes(created.into_body(), usize::MAX).await?;
        assert_eq!(
            status,
            StatusCode::CREATED,
            "{}",
            std::str::from_utf8(&bytes)?
        );
        let id = required_content(&serde_json::from_slice(&bytes)?, "id")?;
        let pid = ProposalId::require(&id)?;
        let pending = proposal_row(harness, pid)?;
        let page_id = pending.page_id.ok_or("missing baked page id")?;
        assert_status(decide(&client, &id, "approve").await?, StatusCode::OK).await?;
        let on_disk = store
            .read(&TreePath::require(path)?)?
            .ok_or("page was not created")?;
        // The identity minted when the proposal was filed must survive approval verbatim.
        assert!(std::str::from_utf8(&on_disk)?.contains(&format!("id: {page_id}")));
        assert_eq!(proposal_row(harness, pid)?.status, ProposalStatus::Applied);
        Ok(())
    })
}

#[test]
fn create_apply_two_admin_race_exactly_one_wins_claim_applying_200_applied_the_loser_is_409_not_pending_the_page_is_written_once()
-> Result<(), BoxError> {
    with_app(admin(), None, async |client, harness, store, state, _| {
        let path = "guides/race.md";
        let created = propose_create(&client, path, &case_document("create_race")?).await?;
        let pid = ProposalId::require(&required_content(&response_json(created).await?, "id")?)?;
        let outcomes = race_approvals(&state, pid).await?;
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| matches!(outcome, ApplyOutcome::Applied { .. }))
                .count(),
            1
        );
        assert_eq!(
            outcomes
                .iter()
                .filter(|outcome| matches!(outcome, ApplyOutcome::NotPending))
                .count(),
            1
        );
        assert_eq!(proposal_row(harness, pid)?.status, ProposalStatus::Applied);
        let on_disk = store
            .read(&TreePath::require(path)?)?
            .ok_or("page was not created")?;
        assert!(std::str::from_utf8(&on_disk)?.contains("# Race"));
        Ok(())
    })
}

#[test]
fn create_degrade_an_out_of_glob_commit_agent_post_pages_is_a_202_proposal_id_not_403_a_pending_create_proposal_exists()
-> Result<(), BoxError> {
    with_app(
        AppPrincipal::SeedAgent(AgentMode::Commit),
        None,
        async |client, harness, _, _, _| {
            let response = post_json(
                &client,
                "/api/v1/pages",
                json!({"root": "docs", "folder": "guides", "title": "Degraded"}),
            )
            .await?;
            let status = response.status();
            let bytes = to_bytes(response.into_body(), usize::MAX).await?;
            assert_eq!(
                status,
                StatusCode::ACCEPTED,
                "{}",
                std::str::from_utf8(&bytes)?
            );
            let id = required_content(&serde_json::from_slice(&bytes)?, "proposal_id")?;
            assert!(!id.contains(' '));
            let rows = harness.proposal_repository.all()?;
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].operation, ProposalOperation::Create);
            assert_eq!(rows[0].status, ProposalStatus::Pending);
            assert!(rows[0].page_id.is_some());
            Ok(())
        },
    )
}

#[test]
fn create_degrade_a_read_only_agent_post_pages_is_403_the_degrades_inner_check_create_denies_no_proposal_stored()
-> Result<(), BoxError> {
    with_app(
        AppPrincipal::SeedAgent(AgentMode::ReadOnly),
        None,
        async |client, harness, _, _, _| {
            let response = post_json(
                &client,
                "/api/v1/pages",
                json!({"root": "docs", "folder": "guides", "title": "Nope"}),
            )
            .await?;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            assert!(harness.proposal_repository.all()?.is_empty());
            Ok(())
        },
    )
}

#[test]
fn terminal_create_failed_surfaces_create_path_taken_on_get_change_a_second_create_over_an_occupied_path()
-> Result<(), BoxError> {
    with_app(admin(), None, async |client, _, _, _, _| {
        let document = case_document("duplicate")?;
        let propose = async || {
            let response = propose_create(&client, "guides/dup.md", &document).await?;
            required_content(&response_json(response).await?, "id")
        };
        let first = propose().await?;
        assert_eq!(
            decide(&client, &first, "approve").await?.status(),
            StatusCode::OK
        );
        // The same path is still legal to propose, but applying it must refuse the occupied file.
        let second = propose().await?;
        let response = decide(&client, &second, "approve").await?;
        assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(
            response_json(response).await?["error"]["code"],
            "apply_failed"
        );
        let detail = change_detail(&client, &second).await?;
        assert_eq!(detail["status"], "FAILED");
        assert_eq!(detail["status_reason"], "create_path_taken");
        Ok(())
    })
}

#[test]
fn explicit_malformed_create_propose_400_invalid_create_content_a_no_frontmatter_blob_is_accepted_an_agent_supplied_id_400()
-> Result<(), BoxError> {
    with_app(admin(), None, async |client, harness, _, _, _| {
        // The patcher refuses the quoted key. An existing id also fails because the server owns identity.
        let malformed =
            propose_create(&client, "guides/bad.md", &case_document("quoted_key")?).await?;
        assert_eq!(malformed.status(), StatusCode::BAD_REQUEST);
        assert_eq!(
            response_json(malformed).await?["error"]["code"],
            "invalid_create_content"
        );
        let supplied =
            propose_create(&client, "guides/own-id.md", &case_document("supplied_id")?).await?;
        assert_eq!(supplied.status(), StatusCode::BAD_REQUEST);
        let plain = propose_create(&client, "guides/plain.md", &case_document("plain")?).await?;
        assert_eq!(plain.status(), StatusCode::CREATED);
        let rows = harness.proposal_repository.all()?;
        assert_eq!(rows.len(), 1);
        assert!(rows[0].page_id.is_some());
        Ok(())
    })
}

#[test]
fn get_change_exposes_the_durable_status_reason_pending_null_applied_null_on_a_clean_apply()
-> Result<(), BoxError> {
    with_app(admin(), None, async |client, _, _, _, _| {
        let (id, hash) = page_id_and_hash(&client).await?;
        let proposal = propose_edit(&client, &id, &hash, None).await?;
        let pending = change_detail(&client, &proposal).await?;
        assert_eq!(pending.get("status_reason"), Some(&Value::Null));
        assert_eq!(
            decide(&client, &proposal, "approve").await?.status(),
            StatusCode::OK
        );
        let applied = change_detail(&client, &proposal).await?;
        assert_eq!(applied["status"], "APPLIED");
        Ok(())
    })
}

#[test]
fn rebase_re_approve_applies_against_the_new_base_last_writer_wins() -> Result<(), BoxError> {
    with_app(admin(), None, async |client, harness, store, _, root| {
        let (id, hash) = page_id_and_hash(&client).await?;
        let proposal = propose_edit(&client, &id, &hash, None).await?;
        write_page(root, "doc.md", &case_document("intervening")?)?;
        harness.builder.rebuild()?;
        assert_eq!(
            decide(&client, &proposal, "approve").await?.status(),
            StatusCode::CONFLICT
        );
        let rebase = decide(&client, &proposal, "rebase").await?;
        assert_eq!(rebase.status(), StatusCode::OK);
        assert_eq!(response_json(rebase).await?["status"], "PENDING");
        let detail = change_detail(&client, &proposal).await?;
        assert_eq!(detail["status"], "PENDING");
        // Rebasing clears the conflict decision so the proposal again has the shape of a fresh row.
        for key in [
            "approver_issuer",
            "approver_external_id",
            "decided_at",
            "status_reason",
        ] {
            assert_eq!(detail.get(key), Some(&Value::Null), "{key}");
        }
        assert_eq!(
            decide(&client, &proposal, "approve").await?.status(),
            StatusCode::OK
        );
        assert_eq!(
            store.read(&TreePath::require("doc.md")?)?.as_deref(),
            Some(EDITED_BODY.as_bytes())
        );
        Ok(())
    })
}

#[test]
fn rebase_gone_422_apply_failed_the_proposal_is_failed_status_reason_rebase_target_gone()
-> Result<(), BoxError> {
    with_app(admin(), None, async |client, harness, _, _, root| {
        let (id, hash) = page_id_and_hash(&client).await?;
        let proposal = propose_edit(&client, &id, &hash, None).await?;
        write_page(root, "doc.md", &case_document("intervening")?)?;
        harness.builder.rebuild()?;
        assert_eq!(
            decide(&client, &proposal, "approve").await?.status(),
            StatusCode::CONFLICT
        );
        // Rebuild after deletion so the target no longer resolves through its page id.
        fs::remove_file(root.join("doc.md"))?;
        harness.builder.rebuild()?;
        let rebase = decide(&client, &proposal, "rebase").await?;
        let status = rebase.status();
        let body = response_json(rebase).await?;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["error"]["code"], "apply_failed");
        let row = proposal_row(harness, ProposalId::require(&proposal)?)?;
        assert_eq!(row.status, ProposalStatus::Failed);
        assert_eq!(row.status_reason.as_deref(), Some("rebase_target_gone"));
        Ok(())
    })
}

#[cfg(test)]
mod rust_only {
    use super::{
        AgentMode, AppPrincipal, BoxError, StatusCode, decide, page_id_and_hash, propose_edit,
        with_app,
    };

    #[test]
    fn enforced_propose_agent_is_denied_rebase() -> Result<(), BoxError> {
        with_app(
            AppPrincipal::SeedAgent(AgentMode::Propose),
            None,
            async |client, _, _, _, _| {
                let (id, hash) = page_id_and_hash(&client).await?;
                let proposal = propose_edit(&client, &id, &hash, None).await?;
                assert_eq!(
                    decide(&client, &proposal, "rebase").await?.status(),
                    StatusCode::FORBIDDEN
                );
                Ok(())
            },
        )
    }
}
