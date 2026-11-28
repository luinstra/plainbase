//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/AgentDirectCommitAuthzRouteTest.kt`.
//!
//! The fixture defaults to enforced policy and resolves a real agent or a role-backed human.
//! Both edits use the same request shape so the route can demonstrate direct writes and proposals
//! based on token mode and path, including which decision was audited. Proposal application must
//! retain its own write origin so approving an out-of-glob edit cannot create another proposal.

#[path = "../../plainbase-git/tests/support/git_oracle.rs"]
pub mod git_oracle;
#[path = "../../plainbase-git/tests/support/git_repo.rs"]
pub mod git_repo;
#[path = "../../plainbase-git/tests/support/provider.rs"]
pub mod provider;

use std::fmt;
use std::net::{IpAddr, Ipv4Addr};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;

use axum::body::{Body, to_bytes};
use axum::response::Response;
use axum::{Extension, Router};
use http::{Method, Request, StatusCode, header};
use plainbase_domain::content::TreePath;
use plainbase_domain::history::{CommitIdentity, HistoryError, HistoryProvider};
use plainbase_domain::kt::{Clock, SystemClock, decode_to_string};
use plainbase_domain::page::{PageId, ProposalId};
use plainbase_domain::principal::{Agent, Human, Principal};
use plainbase_domain::repository::{
    AgentMode, AuditEntry, AuditRepository, ProposalOperation, ProposalRepository, ProposalStatus,
    Role, RoleRepository, Supersession,
};
use plainbase_domain::root::{RootName, RootedPath};
use plainbase_domain::service::{
    ApplyOutcome, CitationFactory, CommitGlob, Edit, ProposalFacade, ProposeCommand,
    WriteHistoryHook,
};
use plainbase_fs::LocalContentStore;
use plainbase_git::{GitExecutor, NoOpHistoryProvider};
use plainbase_http::routes::EmbeddedFrontend;
use plainbase_http::{HttpAdmission, READ_TIMEOUT, RouteState, plainbase_module};
use plainbase_protocol::{JsonText, JsonTree};
use plainbase_store::search::{Fts5SearchProvider, SearchDb};
use plainbase_testkit::{IndexHarness, IndexHarnessOptions, write_page};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

pub mod support;
use git_oracle::GitOracle;
use provider::provider_over;
use support::rest::{BoxError, TestRouteOptions, fixed_principal, test_route_context};
use support::rest_auth::primitive_content;
use support::rest_multiroot::finish_rest_fixture;
use support::rest_write::WriteHistoryFactory;

pub const CITATIONS: CitationFactory = CitationFactory;
pub const MARKDOWN: &str = "text/markdown";
pub const IN_ID: &str = "0190aaaa-bbbb-7ccc-8ddd-0000000000d1";
pub const OUT_ID: &str = "0190aaaa-bbbb-7ccc-8ddd-0000000000d2";
pub const IN_DOC: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/agent-direct-commit-authz/in.md"
));
pub const OUT_DOC: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/agent-direct-commit-authz/out.md"
));
pub const EDITED: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/agent-direct-commit-authz/edited.md"
));

pub struct AppOptions<'a> {
    pub role: Option<Role>,
    pub seed_agent_mode: Option<AgentMode>,
    /// `None` uses the fixture's `docs/**` rule. An empty list exercises the default server policy.
    pub globs: Option<Vec<CommitGlob>>,
    pub enforced: bool,
    /// The attribution case uses a real Git provider over the disposable content tree.
    pub history_factory: Option<WriteHistoryFactory<'a>>,
}

impl Default for AppOptions<'_> {
    fn default() -> Self {
        Self {
            role: None,
            seed_agent_mode: None,
            globs: None,
            enforced: true,
            history_factory: None,
        }
    }
}

impl fmt::Debug for AppOptions<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AppOptions")
            .field("enforced", &self.enforced)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub struct App<'a> {
    pub client: Router,
    pub harness: &'a IndexHarness,
    pub store: &'a LocalContentStore,
    pub root: &'a Path,
    state: RouteState,
    admission: Arc<HttpAdmission>,
}

/// Mounts the full module over stable in-glob and out-of-glob pages in a fresh local tree.
pub fn with_app<T>(
    principal: Principal,
    options: AppOptions<'_>,
    block: impl AsyncFnOnce(App<'_>) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    let root = tempfile::Builder::new()
        .prefix("plainbase-direct-commit")
        .tempdir()?;
    let pages = [
        ("docs/in.md", IN_ID, IN_DOC),
        ("notes/out.md", OUT_ID, OUT_DOC),
    ];
    for (path, _, doc) in pages {
        write_page(root.path(), path, doc)?;
    }
    let store = Arc::new(LocalContentStore::new(root.path().to_owned())?);
    let history: Arc<dyn HistoryProvider> = match options.history_factory {
        Some(factory) => factory(root.path())?,
        None => Arc::new(NoOpHistoryProvider),
    };
    let harness = IndexHarness::with_options(
        root.path(),
        IndexHarnessOptions {
            content_store: Some(store.clone()),
            history: Some(history.clone()),
            ..IndexHarnessOptions::default()
        },
    )?;
    let mut route_search = None;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        history.prepare()?;
        for (path, id, _) in pages {
            harness.id_map.bind(
                &RootedPath {
                    root: RootName::PRIMARY,
                    path: TreePath::require(path)?,
                },
                PageId::require(id)?,
                false,
                &Supersession::none(),
            )?;
        }
        harness.builder.rebuild()?;
        let resolved = match (options.seed_agent_mode, principal) {
            (Some(mode), _) => Principal::Agent(Agent {
                token_id: harness.api_tokens.mint("ci", mode, None)?.id,
            }),
            (None, Principal::Human(human)) => {
                let role = options
                    .role
                    .ok_or("a human test principal requires a role")?;
                harness.role_repository.upsert(
                    &human.issuer,
                    &human.external_id,
                    role,
                    SystemClock.now(),
                )?;
                Principal::Human(human)
            }
            (None, principal) => principal,
        };
        let agent_direct_commit_globs = match options.globs {
            Some(globs) => globs,
            None => vec![CommitGlob::parse("docs/**", RootName::PRIMARY)?],
        };
        // The read context needs a real FTS provider, independent of publication in this fixture.
        let search_db = route_search.insert(Arc::new(SearchDb::new(
            &harness.data_dir().join("route-search/search.db"),
        )?));
        let state = test_route_context(
            &harness,
            Arc::new(Fts5SearchProvider::new(search_db.clone())),
            TestRouteOptions {
                enforced: options.enforced,
                write_pipeline: Some(harness.write_pipeline(
                    Some(Arc::new(CommitToHistory(history.clone()))),
                    None,
                    None,
                )),
                history,
                agent_direct_commit_globs,
                extract: Some(Box::new(fixed_principal(resolved))),
                ..TestRouteOptions::default()
            },
        )?
        .seal();
        let admission = Arc::new(HttpAdmission::new());
        if !admission.arm()? {
            return Err("REST fixture admission closed before mounting routes".into());
        }
        let client = plainbase_module(
            state.clone(),
            EmbeddedFrontend::embedded(),
            None,
            CancellationToken::new(),
        )?
        .into_router(admission.clone(), READ_TIMEOUT)
        .layer(Extension(IpAddr::V4(Ipv4Addr::LOCALHOST)));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(block(App {
            client,
            harness: &harness,
            store: &store,
            root: root.path(),
            state,
            admission,
        }))
    }));
    // Join request work before closing databases. The temporary tree is removed last, even on unwind.
    let search_closed = route_search.map_or(Ok(()), |db| db.close().map_err(Into::into));
    finish_rest_fixture(outcome, [search_closed, harness.close()])
}

impl App<'_> {
    pub async fn hash_of(&self, id: &str) -> Result<String, BoxError> {
        let request = Request::builder()
            .uri(format!("/api/v1/pages/{id}"))
            .body(Body::empty())?;
        let response = self.client.clone().oneshot(request).await?;
        let bytes = to_bytes(response.into_body(), usize::MAX).await?;
        let body = JsonTree::parse(&decode_to_string(&bytes))?;
        let JsonTree::Object(fields) = &body else {
            return Err("page response must be a JSON object".into());
        };
        match fields.get(&JsonText::from("content_hash")) {
            Some(JsonTree::String(text) | JsonTree::Literal(text)) => Ok(text.to_utf8()?),
            Some(JsonTree::Null) => Ok("null".to_owned()),
            _ => Err("page response lacks a primitive content_hash".into()),
        }
    }

    pub async fn put_edit(
        &self,
        id: &str,
        base_hash: &str,
        body: Option<&str>,
    ) -> Result<Response, BoxError> {
        let request = Request::builder()
            .method(Method::PUT)
            .uri(format!("/api/v1/pages/{id}"))
            .header(header::IF_MATCH, format!("\"{base_hash}\""))
            .header(header::CONTENT_TYPE, MARKDOWN)
            .body(Body::from(body.unwrap_or(EDITED).to_owned()))?;
        Ok(self.client.clone().oneshot(request).await?)
    }

    pub async fn post_create(
        &self,
        folder: &str,
        title: Option<&str>,
    ) -> Result<Response, BoxError> {
        let title = title.unwrap_or("newpage");
        let request = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/pages")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(format!(
                r#"{{"root":"docs","folder":"{folder}","title":"{title}"}}"#
            )))?;
        Ok(self.client.clone().oneshot(request).await?)
    }

    /// The agent approval case calls the mounted application's guarded facade with an explicit
    /// principal. Use its admitted blocking hop so the facade stays off the async worker.
    pub async fn with_proposals<T: Send + 'static>(
        &self,
        call: impl FnOnce(&dyn ProposalFacade) -> T + Send + 'static,
    ) -> Result<T, BoxError> {
        let admitted = self
            .admission
            .try_admit()
            .map_err(|refusal| refusal.message())?;
        Ok(self
            .state
            .blocking()
            .run(&admitted, move |services| call(services.proposals()))
            .await?)
    }
}

pub fn edits(rows: Vec<AuditEntry>) -> impl Iterator<Item = AuditEntry> {
    rows.into_iter().filter(|entry| entry.action == "EDIT")
}

pub fn creates(rows: Vec<AuditEntry>) -> impl Iterator<Item = AuditEntry> {
    rows.into_iter().filter(|entry| entry.action == "CREATE")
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

fn assert_audit_decision(mut rows: impl Iterator<Item = AuditEntry>, decision: &str) {
    assert_eq!(
        rows.next().map(|entry| entry.decision).as_deref(),
        Some(decision)
    );
    assert_eq!(rows.next(), None, "expected exactly one matching audit row");
}

#[test]
fn master_a_commit_agents_identical_put_is_a_200_direct_commit_in_glob_and_a_202_degrade_out_of_glob()
-> Result<(), BoxError> {
    with_app(
        Principal::Anonymous,
        AppOptions {
            seed_agent_mode: Some(AgentMode::Commit),
            ..AppOptions::default()
        },
        async |app| {
            let direct = app
                .put_edit(IN_ID, &app.hash_of(IN_ID).await?, None)
                .await?;
            let status = direct.status();
            let body = to_bytes(direct.into_body(), usize::MAX).await?;
            assert_eq!(status, StatusCode::OK, "{}", decode_to_string(&body));
            assert_eq!(
                app.store
                    .read(&TreePath::require("docs/in.md")?)?
                    .as_deref(),
                Some(EDITED.as_bytes())
            );
            assert!(app.harness.proposal_repository.all()?.is_empty());
            let resource = format!("docs:{IN_ID}");
            assert_audit_decision(
                edits(app.harness.audit_repository.recent(50)?)
                    .filter(|entry| entry.resource == resource),
                "allowed",
            );

            // Use the same request shape and edited bytes so the path is what changes the decision.
            let degraded = app
                .put_edit(OUT_ID, &app.hash_of(OUT_ID).await?, None)
                .await?;
            let status = degraded.status();
            let body = to_bytes(degraded.into_body(), usize::MAX).await?;
            assert_eq!(status, StatusCode::ACCEPTED, "{}", decode_to_string(&body));
            assert_eq!(primitive_content(&body, &[], "degraded")?, "true");
            assert_eq!(primitive_content(&body, &[], "status")?, "PENDING");
            primitive_content(&body, &[], "proposal_id")?;
            // A queued edit must carry the server-rendered diff in the HTTP response itself.
            assert!(!primitive_content(&body, &[], "unified_diff")?.is_empty());
            assert_eq!(
                app.store
                    .read(&TreePath::require("notes/out.md")?)?
                    .as_deref(),
                Some(OUT_DOC.as_bytes())
            );
            assert_eq!(app.harness.proposal_repository.all()?.len(), 1);
            assert_audit_decision(
                edits(app.harness.audit_repository.recent(50)?)
                    .filter(|entry| entry.resource == "docs:proposal"),
                "allowed",
            );
            Ok(())
        },
    )
}

#[test]
fn mode_gate_first_a_propose_agent_on_an_in_glob_path_still_degrades_the_glob_is_a_commit_capability()
-> Result<(), BoxError> {
    with_app(
        Principal::Anonymous,
        AppOptions {
            seed_agent_mode: Some(AgentMode::Propose),
            ..AppOptions::default()
        },
        async |app| {
            let response = app
                .put_edit(IN_ID, &app.hash_of(IN_ID).await?, None)
                .await?;
            assert_eq!(response.status(), StatusCode::ACCEPTED);
            assert_eq!(
                app.store
                    .read(&TreePath::require("docs/in.md")?)?
                    .as_deref(),
                Some(IN_DOC.as_bytes())
            );
            assert_eq!(app.harness.proposal_repository.all()?.len(), 1);
            Ok(())
        },
    )
}

#[test]
fn read_only_agent_403_a_denied_edit_proposal_audit_row_no_proposal_disk_unchanged()
-> Result<(), BoxError> {
    with_app(
        Principal::Anonymous,
        AppOptions {
            seed_agent_mode: Some(AgentMode::ReadOnly),
            ..AppOptions::default()
        },
        async |app| {
            let response = app
                .put_edit(IN_ID, &app.hash_of(IN_ID).await?, None)
                .await?;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            assert!(app.harness.proposal_repository.all()?.is_empty());
            assert_eq!(
                app.store
                    .read(&TreePath::require("docs/in.md")?)?
                    .as_deref(),
                Some(IN_DOC.as_bytes())
            );
            assert_audit_decision(
                edits(app.harness.audit_repository.recent(50)?)
                    .filter(|entry| entry.resource == "docs:proposal"),
                "denied",
            );
            Ok(())
        },
    )
}

#[test]
fn default_globs_every_agent_write_even_a_commit_degrades_202_disk_unchanged()
-> Result<(), BoxError> {
    with_app(
        Principal::Anonymous,
        AppOptions {
            seed_agent_mode: Some(AgentMode::Commit),
            globs: Some(vec![]),
            ..AppOptions::default()
        },
        async |app| {
            let response = app
                .put_edit(IN_ID, &app.hash_of(IN_ID).await?, None)
                .await?;
            assert_eq!(response.status(), StatusCode::ACCEPTED);
            assert_eq!(
                app.store
                    .read(&TreePath::require("docs/in.md")?)?
                    .as_deref(),
                Some(IN_DOC.as_bytes())
            );
            assert_eq!(app.harness.proposal_repository.all()?.len(), 1);
            Ok(())
        },
    )
}

#[test]
fn a_human_editor_put_is_still_a_200_direct_write_a_human_is_never_glob_checked()
-> Result<(), BoxError> {
    with_app(
        Principal::Human(Human {
            issuer: "builtin".into(),
            external_id: "editor".into(),
        }),
        AppOptions {
            role: Some(Role::Editor),
            ..AppOptions::default()
        },
        async |app| {
            // The path is outside the glob so a glob check on this human would change the outcome.
            let response = app
                .put_edit(OUT_ID, &app.hash_of(OUT_ID).await?, None)
                .await?;
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                app.store
                    .read(&TreePath::require("notes/out.md")?)?
                    .as_deref(),
                Some(EDITED.as_bytes())
            );
            assert!(app.harness.proposal_repository.all()?.is_empty());
            Ok(())
        },
    )
}

#[test]
fn revoked_commit_token_in_glob_agent_mode_for_null_fail_safe_degrades_the_propose_gate_then_denies_403()
-> Result<(), BoxError> {
    with_app(
        Principal::Anonymous,
        AppOptions {
            seed_agent_mode: Some(AgentMode::Commit),
            ..AppOptions::default()
        },
        async |app| {
            // Read the hash while the token is live. The route fixture keeps the resolved agent
            // after revocation so the facade must handle a missing mode and recheck proposal access.
            let base_hash = app.hash_of(IN_ID).await?;
            let tokens = app.harness.api_tokens.list()?;
            assert_eq!(tokens.len(), 1);
            app.harness.api_tokens.revoke(&tokens[0].id)?;
            let response = app.put_edit(IN_ID, &base_hash, None).await?;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
            assert_eq!(
                app.store
                    .read(&TreePath::require("docs/in.md")?)?
                    .as_deref(),
                Some(IN_DOC.as_bytes())
            );
            assert!(app.harness.proposal_repository.all()?.is_empty());
            assert_audit_decision(
                edits(app.harness.audit_repository.recent(50)?)
                    .filter(|entry| entry.resource == "docs:proposal"),
                "denied",
            );
            Ok(())
        },
    )
}

#[test]
fn agent_create_a_propose_agent_post_pages_degrades_to_a_create_proposal_202_no_page_created_an_allowed_create_proposal_audit()
-> Result<(), BoxError> {
    with_app(
        Principal::Anonymous,
        AppOptions {
            seed_agent_mode: Some(AgentMode::Propose),
            ..AppOptions::default()
        },
        async |app| {
            let response = app.post_create("docs", None).await?;
            let status = response.status();
            let body = to_bytes(response.into_body(), usize::MAX).await?;
            assert_eq!(status, StatusCode::ACCEPTED, "{}", decode_to_string(&body));
            assert!(!primitive_content(&body, &[], "proposal_id")?.is_empty());
            assert_eq!(
                app.store.read(&TreePath::require("docs/newpage.md")?)?,
                None
            );
            let proposals = app.harness.proposal_repository.all()?;
            assert_eq!(proposals.len(), 1);
            assert_eq!(proposals[0].operation, ProposalOperation::Create);
            assert_audit_decision(
                creates(app.harness.audit_repository.recent(50)?)
                    .filter(|entry| entry.resource == "docs:proposal"),
                "allowed",
            );
            Ok(())
        },
    )
}

#[test]
fn agent_create_a_commit_agent_out_of_glob_post_pages_degrades_202_no_page_created_a_pending_create_proposal()
-> Result<(), BoxError> {
    with_app(
        Principal::Anonymous,
        AppOptions {
            seed_agent_mode: Some(AgentMode::Commit),
            ..AppOptions::default()
        },
        async |app| {
            assert_eq!(
                app.post_create("notes", None).await?.status(),
                StatusCode::ACCEPTED
            );
            assert_eq!(
                app.store.read(&TreePath::require("notes/newpage.md")?)?,
                None
            );
            let proposals = app.harness.proposal_repository.all()?;
            assert_eq!(proposals.len(), 1);
            assert_eq!(proposals[0].status, ProposalStatus::Pending);
            Ok(())
        },
    )
}

#[test]
fn agent_create_a_commit_agent_in_glob_docs_post_pages_is_a_201_direct_create()
-> Result<(), BoxError> {
    with_app(
        Principal::Anonymous,
        AppOptions {
            seed_agent_mode: Some(AgentMode::Commit),
            ..AppOptions::default()
        },
        async |app| {
            assert_eq!(
                app.post_create("docs", None).await?.status(),
                StatusCode::CREATED
            );
            assert!(
                app.store
                    .read(&TreePath::require("docs/newpage.md")?)?
                    .is_some()
            );
            assert_audit_decision(creates(app.harness.audit_repository.recent(50)?), "allowed");
            Ok(())
        },
    )
}

#[test]
fn agent_create_a_commit_agent_under_the_default_empty_globs_degrades_202_no_page_created()
-> Result<(), BoxError> {
    with_app(
        Principal::Anonymous,
        AppOptions {
            seed_agent_mode: Some(AgentMode::Commit),
            globs: Some(vec![]),
            ..AppOptions::default()
        },
        async |app| {
            assert_eq!(
                app.post_create("docs", None).await?.status(),
                StatusCode::ACCEPTED
            );
            assert_eq!(
                app.store.read(&TreePath::require("docs/newpage.md")?)?,
                None
            );
            assert_eq!(app.harness.proposal_repository.all()?.len(), 1);
            Ok(())
        },
    )
}

#[test]
fn agent_create_a_read_only_agent_post_pages_is_403_the_degrades_inner_check_create_denies_no_page_no_proposal()
-> Result<(), BoxError> {
    with_app(
        Principal::Anonymous,
        AppOptions {
            seed_agent_mode: Some(AgentMode::ReadOnly),
            ..AppOptions::default()
        },
        async |app| {
            assert_eq!(
                app.post_create("docs", None).await?.status(),
                StatusCode::FORBIDDEN
            );
            assert_eq!(
                app.store.read(&TreePath::require("docs/newpage.md")?)?,
                None
            );
            assert!(app.harness.proposal_repository.all()?.is_empty());
            assert_audit_decision(
                creates(app.harness.audit_repository.recent(50)?)
                    .filter(|entry| entry.resource == "docs:proposal"),
                "denied",
            );
            Ok(())
        },
    )
}

#[test]
fn agent_create_a_human_editor_post_pages_is_still_a_201_a_human_is_never_glob_checked()
-> Result<(), BoxError> {
    with_app(
        Principal::Human(Human {
            issuer: "builtin".into(),
            external_id: "editor".into(),
        }),
        AppOptions {
            role: Some(Role::Editor),
            ..AppOptions::default()
        },
        async |app| {
            assert_eq!(
                app.post_create("docs", None).await?.status(),
                StatusCode::CREATED
            );
            assert!(
                app.store
                    .read(&TreePath::require("docs/newpage.md")?)?
                    .is_some()
            );
            Ok(())
        },
    )
}

#[test]
fn git_attribution_an_in_glob_commit_agents_direct_commit_is_git_attributed_to_the_agent_author_committer_not_plainbase()
-> Result<(), BoxError> {
    let home = tempfile::Builder::new()
        .prefix("plainbase-direct-commit-git-home")
        .tempdir()?;
    with_app(
        Principal::Anonymous,
        AppOptions {
            seed_agent_mode: Some(AgentMode::Commit),
            history_factory: Some(Box::new(|root| {
                let exec = GitExecutor::new(root, home.path());
                Ok(Arc::new(provider_over(exec, root, home.path())))
            })),
            ..AppOptions::default()
        },
        async |app| {
            let tokens = app.harness.api_tokens.list()?;
            let [agent] = tokens.as_slice() else {
                return Err("expected one agent token".into());
            };
            let response = app
                .put_edit(IN_ID, &app.hash_of(IN_ID).await?, None)
                .await?;
            assert_eq!(response.status(), StatusCode::OK);

            let head = GitOracle::open(app.root).commit("HEAD");
            // Both identities use the token's label and synthetic address on a direct write.
            let email = format!("{}@agent.plainbase.local", agent.id);
            assert_eq!(head.author.name, b"ci");
            assert_eq!(head.author.email, email.as_bytes());
            assert_eq!(head.committer.name, b"ci");
            assert_eq!(head.committer.email, email.as_bytes());
            Ok(())
        },
    )
}

#[test]
fn missing_page_commit_404_page_not_found_direct_not_a_stale_base_degrade_no_proposal_an_edit_id_audit_row()
-> Result<(), BoxError> {
    with_app(
        Principal::Anonymous,
        AppOptions {
            seed_agent_mode: Some(AgentMode::Commit),
            ..AppOptions::default()
        },
        async |app| {
            let unknown = "0190aaaa-bbbb-7ccc-8ddd-0000000000ff";
            let response = app
                .put_edit(unknown, &format!("sha256:{}", "0".repeat(64)), None)
                .await?;
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            let body = to_bytes(response.into_body(), usize::MAX).await?;
            assert_eq!(
                primitive_content(&body, &["error"], "code")?,
                "page_not_found"
            );
            assert!(app.harness.proposal_repository.all()?.is_empty());
            // An unknown ID resolves to no root, so its audit resource is the bare ID.
            assert_audit_decision(
                edits(app.harness.audit_repository.recent(50)?)
                    .filter(|entry| entry.resource == unknown),
                "allowed",
            );
            Ok(())
        },
    )
}

#[test]
fn tombstoned_id_commit_the_frozen_409_page_deleted_never_404_one_write_vocabulary_regardless_of_principal()
-> Result<(), BoxError> {
    with_app(
        Principal::Anonymous,
        AppOptions {
            seed_agent_mode: Some(AgentMode::Commit),
            ..AppOptions::default()
        },
        async |app| {
            let retired = "0190aaaa-bbbb-7ccc-8ddd-0000000000fe";
            let gone = RootedPath {
                root: RootName::PRIMARY,
                path: TreePath::require("notes/gone.md")?,
            };
            // A second ID at the same rooted path proves the first is gone without a live binding.
            for id in [retired, "0190aaaa-bbbb-7ccc-8ddd-0000000000fd"] {
                app.harness.id_map.bind(
                    &gone,
                    PageId::require(id)?,
                    false,
                    &Supersession::none(),
                )?;
            }
            let response = app
                .put_edit(retired, &format!("sha256:{}", "0".repeat(64)), None)
                .await?;
            assert_eq!(response.status(), StatusCode::CONFLICT);
            let body = to_bytes(response.into_body(), usize::MAX).await?;
            let body: serde_json::Value = serde_json::from_slice(&body)?;
            // A proven deletion has the same conflict as a direct save by a non-agent principal.
            assert_eq!(body["error"]["reason"], "page_deleted");
            assert_eq!(
                body["error"].get("current_content"),
                Some(&serde_json::Value::Null)
            );
            assert!(app.harness.proposal_repository.all()?.is_empty());
            Ok(())
        },
    )
}

#[test]
fn put_path_stale_base_400_a_commit_agent_out_of_glob_whose_base_hash_no_longer_matches_disk_400_stale_base_no_proposal()
-> Result<(), BoxError> {
    let drifted = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/agent-direct-commit-authz/drifted.md"
    ));
    let expected = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/agent-direct-commit-authz/error-stale-base.json"
    ));
    with_app(
        Principal::Anonymous,
        AppOptions {
            seed_agent_mode: Some(AgentMode::Commit),
            ..AppOptions::default()
        },
        async |app| {
            let stale_hash = app.hash_of(OUT_ID).await?;
            // Publish the edit from disk before the degrade path checks the old proposal base.
            write_page(app.root, "notes/out.md", drifted)?;
            app.harness.builder.rebuild()?;
            let response = app.put_edit(OUT_ID, &stale_hash, None).await?;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            let body = to_bytes(response.into_body(), usize::MAX).await?;
            assert_eq!(
                JsonTree::parse(&decode_to_string(&body))?,
                JsonTree::parse(expected)?
            );
            assert!(app.harness.proposal_repository.all()?.is_empty());
            Ok(())
        },
    )
}

#[test]
fn _6a_admin_human_approving_an_out_of_glob_proposal_applies_cleanly_the_apply_is_never_glob_checked()
-> Result<(), BoxError> {
    with_app(
        Principal::Human(Human {
            issuer: "builtin".into(),
            external_id: "admin".into(),
        }),
        AppOptions {
            role: Some(Role::Admin),
            ..AppOptions::default()
        },
        async |app| {
            let out_hash = app.hash_of(OUT_ID).await?;
            let proposed_content = serde_json::to_string(EDITED)?;
            let request = Request::post("/api/v1/changes")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(format!(r#"{{"operation":"edit","page_id":"{OUT_ID}","base_hash":"{out_hash}","proposed_content":{proposed_content},"rationale":"r"}}"#)))?;
            let created = app.client.clone().oneshot(request).await?;
            assert_eq!(created.status(), StatusCode::CREATED);
            let body = to_bytes(created.into_body(), usize::MAX).await?;
            let id = primitive_content(&body, &[], "id")?;

            // Approval carries the proposal origin through the inner write of this out-of-glob edit.
            let request =
                Request::post(format!("/api/v1/changes/{id}/approve")).body(Body::empty())?;
            assert_eq!(
                app.client.clone().oneshot(request).await?.status(),
                StatusCode::OK
            );
            assert_eq!(
                app.store
                    .read(&TreePath::require("notes/out.md")?)?
                    .as_deref(),
                Some(EDITED.as_bytes())
            );
            assert_eq!(
                app.harness
                    .proposal_repository
                    .find_by_id(ProposalId::require(&id)?)?
                    .map(|row| row.status),
                Some(ProposalStatus::Applied)
            );
            Ok(())
        },
    )
}

#[test]
fn _6b_an_off_mode_agent_approver_direct_applies_an_out_of_glob_proposal_page_updates_applied_no_phantom_no_500()
-> Result<(), BoxError> {
    with_app(
        Principal::Anonymous,
        AppOptions {
            seed_agent_mode: Some(AgentMode::Propose),
            globs: Some(vec![]),
            enforced: false,
            ..AppOptions::default()
        },
        async |app| {
            let tokens = app.harness.api_tokens.list()?;
            let [agent] = tokens.as_slice() else {
                return Err("expected one agent token".into());
            };
            let agent = Principal::Agent(Agent {
                token_id: agent.id.clone(),
            });
            let edit = ProposeCommand::Edit(Edit {
                page_id: PageId::require(OUT_ID)?,
                base_hash: CITATIONS.content_hash(OUT_DOC.as_bytes()),
                client_target_path: None,
                proposed_content: EDITED.as_bytes().to_vec(),
                rationale: "r".into(),
                root: None,
            });
            let proposer = agent.clone();
            app.with_proposals(move |proposals| proposals.propose(&proposer, edit))
                .await??;
            let rows = app.harness.proposal_repository.all()?;
            let [row] = rows.as_slice() else {
                return Err("expected one proposal before approval".into());
            };
            let id = row.id;
            // Open policy lets the agent approve. The apply must finish the original row directly.
            let outcome = app
                .with_proposals(move |proposals| proposals.approve(&agent, id))
                .await??;
            assert!(
                matches!(outcome, ApplyOutcome::Applied { .. }),
                "{outcome:?}"
            );
            assert_eq!(
                app.store
                    .read(&TreePath::require("notes/out.md")?)?
                    .as_deref(),
                Some(EDITED.as_bytes())
            );
            assert_eq!(app.harness.proposal_repository.all()?.len(), 1);
            assert_eq!(
                app.harness
                    .proposal_repository
                    .find_by_id(id)?
                    .map(|row| row.status),
                Some(ProposalStatus::Applied)
            );
            Ok(())
        },
    )
}
