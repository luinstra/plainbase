//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/ProposalAuthzRouteTest.kt`.
//!
//! The propose and reject fixtures use enforced policy so the tests exercise the actual gates.
//! The anonymous fixture separately exercises the auth-off author snapshot.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::response::Response;
use http::{Request, StatusCode, header};
use plainbase_domain::kt::{Clock, SystemClock, decode_to_string};
use plainbase_domain::page::{PageId, PageIndex};
use plainbase_domain::principal::{Agent, Human, Principal};
use plainbase_domain::repository::{
    AgentMode, ApiTokenMeta, ApiTokenRepository, ApiTokenRow, AuditRepository, ProposalRepository,
    ProposalSummaryRow, Role, RoleRepository, StoreError,
};
use plainbase_domain::root::{RootName, RootStoreEntry, RootStores};
use plainbase_domain::service::{
    AssetWriteOutcome, CitationFactory, CreateIntent, CreateOutcome, Edit, MutatingFacade,
    PolicyService, ProposalAuthorLabeler, ProposalFacade, ProposalService, ProposeCommand,
    ReindexResult, SaveRequest, SaveResult, ServiceError, UuidV7ProposalIdProvider, WriteOrigin,
};
use plainbase_guard::{GuardedProposalFacade, GuardedProposalFacadePorts, IndexProposalBaseReader};
use plainbase_testkit::{IndexHarness, write_page};
use serde_json::{Value, json};
use time::OffsetDateTime;
use tower::ServiceExt;

use support::rest::{BoxError, RestHarness, TestRouteOptions, fixed_principal};
use support::rest_auth::primitive_content;
use support::rest_module::rest_module_client;
use support::rest_multiroot::finish_rest_fixture;

pub mod support;

pub const JSON: &str = "application/json";
pub const DOC_BODY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/proposal-apply-authz-route/doc.md"
));
const EDITED_BODY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/proposal-authz-route/edited-doc.md"
));

/// Runs the composed router with the same scanned store, FTS and index for reads and proposals.
pub fn with_app<T>(
    enforced: bool,
    principal: Option<Principal>,
    role: Option<Role>,
    seed_agent_mode: Option<AgentMode>,
    block: impl AsyncFnOnce(Router, &IndexHarness, Principal) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    let root = tempfile::Builder::new()
        .prefix("plainbase-proposal-authz")
        .tempdir()?;
    write_page(root.path(), "doc.md", DOC_BODY)?;
    // The store needs the raw path retained by the scan so the proposal can validate its base hash.
    let (harness, parts) = RestHarness::new(
        root.path(),
        |_| Ok(()),
        TestRouteOptions {
            enforced,
            ..TestRouteOptions::default()
        },
    )?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let index = &harness.index;
        let resolved = match (seed_agent_mode, principal) {
            (Some(mode), _) => Principal::Agent(Agent {
                token_id: index.api_tokens.mint("ci", mode, None)?.id,
            }),
            (None, Some(Principal::Human(human))) => {
                index.role_repository.upsert(
                    &human.issuer,
                    &human.external_id,
                    role.ok_or("proposal authorization fixture requires a human role")?,
                    SystemClock.now(),
                )?;
                Principal::Human(human)
            }
            (None, principal) => principal.unwrap_or(Principal::Anonymous),
        };
        let router =
            rest_module_client(parts.with_extract(Box::new(fixed_principal(resolved.clone()))))?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(block(router, index, resolved))
    }));
    finish_rest_fixture(outcome, [harness.close(), root.close().map_err(Into::into)])
}

/// Reads the page identity and base hash through the live read route.
pub async fn page_id_and_hash(client: &Router) -> Result<(String, String), BoxError> {
    let response = client
        .clone()
        .oneshot(Request::get("/api/v1/pages/by-path/docs/doc").body(Body::empty())?)
        .await?;
    let body = body_as_text(response).await?;
    Ok((
        primitive_content(body.as_bytes(), &[], "id")?,
        primitive_content(body.as_bytes(), &[], "content_hash")?,
    ))
}

/// Fails any unexpected access to the apply seam in the propose-only facade fixture.
#[derive(Debug)]
pub struct UnusedMutatingFacade;

impl MutatingFacade for UnusedMutatingFacade {
    fn save(&self, _: &Principal, _: SaveRequest) -> Result<SaveResult, ServiceError> {
        Err(ServiceError::Internal("unused".into()))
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

async fn body_as_text(response: Response) -> Result<String, BoxError> {
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    Ok(decode_to_string(&bytes))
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

async fn propose_edit(
    client: &Router,
    id: &str,
    hash: &str,
    proposed_content: &str,
) -> Result<Response, BoxError> {
    post_json(
        client,
        "/api/v1/changes",
        json!({
            "operation": "edit",
            "page_id": id,
            "base_hash": hash,
            "proposed_content": proposed_content,
            "rationale": "r",
        }),
    )
    .await
}

fn single_proposal(harness: &IndexHarness) -> Result<ProposalSummaryRow, BoxError> {
    let rows = harness.proposal_repository.all()?;
    let [row] = <[_; 1]>::try_from(rows)
        .map_err(|rows: Vec<_>| format!("expected one proposal, found {}", rows.len()))?;
    Ok(row)
}

struct CountingTokens {
    delegate: Arc<dyn ApiTokenRepository>,
    label_lookups: Arc<AtomicUsize>,
}

impl ApiTokenRepository for CountingTokens {
    fn insert(&self, row: ApiTokenRow) -> Result<(), StoreError> {
        self.delegate.insert(row)
    }

    fn find_by_id(&self, id: &str) -> Result<Option<ApiTokenRow>, StoreError> {
        self.delegate.find_by_id(id)
    }

    fn mode_of(&self, id: &str, now: OffsetDateTime) -> Result<Option<AgentMode>, StoreError> {
        self.delegate.mode_of(id, now)
    }

    fn agent_label_by_id(&self, id: &str) -> Result<Option<String>, StoreError> {
        self.label_lookups.fetch_add(1, Ordering::Relaxed);
        self.delegate.agent_label_by_id(id)
    }

    fn touch_if_active(&self, id: &str, at: OffsetDateTime) -> Result<bool, StoreError> {
        self.delegate.touch_if_active(id, at)
    }

    fn revoke(&self, id: &str, at: OffsetDateTime) -> Result<(), StoreError> {
        self.delegate.revoke(id, at)
    }

    fn all(&self) -> Result<Vec<ApiTokenMeta>, StoreError> {
        self.delegate.all()
    }
}

#[test]
fn enforced_a_read_only_agent_is_denied_propose_403() -> Result<(), BoxError> {
    with_app(
        true,
        None,
        None,
        Some(AgentMode::ReadOnly),
        async |app, _, _| {
            let (id, hash) = page_id_and_hash(&app).await?;
            let denied = propose_edit(&app, &id, &hash, "x").await?;
            assert_eq!(denied.status(), StatusCode::FORBIDDEN);
            Ok(())
        },
    )
}

#[test]
fn enforced_a_denied_propose_does_no_author_resolution_before_the_deny_is_audited_thrown_check_first()
-> Result<(), BoxError> {
    let root = tempfile::Builder::new()
        .prefix("plainbase-propose-check-first")
        .tempdir()?;
    write_page(root.path(), "doc.md", DOC_BODY)?;
    let harness = IndexHarness::new(root.path())?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        harness.builder.rebuild()?;
        // Count author lookups on their own repository view so the policy still checks live mode.
        let label_lookups = Arc::new(AtomicUsize::new(0));
        let labeler = Arc::new(ProposalAuthorLabeler::new(
            Arc::new(CountingTokens {
                delegate: harness.api_token_repository.clone(),
                label_lookups: label_lookups.clone(),
            }),
            harness.user_repository.clone(),
        ));
        let policy = Arc::new(PolicyService::new(
            harness.role_repository.clone(),
            harness.api_token_repository.clone(),
            harness.audit_repository.clone(),
            harness.identity_provider.clone(),
            Arc::new(SystemClock),
            true,
            |_| true,
        ));
        let stores = Arc::new(RootStores::new(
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
        ));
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
        let facade = GuardedProposalFacade::new(GuardedProposalFacadePorts {
            policy,
            proposals,
            labeler,
            // A denied edit only exercises propose, so it never calls the apply seam.
            mutate: Arc::new(UnusedMutatingFacade),
            id_provider: harness.identity_provider.clone(),
            current_index: Box::new(move || builder.current()),
            resolver: harness.resolver.clone(),
            availability: harness.availability.clone(),
            absence: harness.absence.clone(),
            policies: harness.policies.clone(),
        });
        let read_only = Principal::Agent(Agent {
            token_id: harness.api_tokens.mint("ci", AgentMode::ReadOnly, None)?.id,
        });
        let snapshot = harness.builder.current();
        let [page] = snapshot.pages() else {
            return Err("expected one indexed fixture page".into());
        };

        let result = facade.propose(
            &read_only,
            ProposeCommand::Edit(Edit {
                page_id: page.id,
                base_hash: page.content_hash.clone(),
                client_target_path: None,
                proposed_content: b"x".to_vec(),
                rationale: "r".to_owned(),
                root: None,
            }),
        );
        assert!(matches!(result, Err(ServiceError::Denied(_))), "{result:?}");
        // The deny audit is the first effect: there was no author lookup or proposal insert.
        assert_eq!(label_lookups.load(Ordering::Relaxed), 0);
        let rows = harness.audit_repository.recent(10)?;
        let [row] = rows.as_slice() else {
            return Err(format!("expected one audit row, found {}", rows.len()).into());
        };
        assert_eq!(row.decision, "denied");
        assert!(harness.proposal_repository.all()?.is_empty());
        Ok(())
    }));
    finish_rest_fixture(outcome, [harness.close(), root.close().map_err(Into::into)])
}

#[test]
fn enforced_a_propose_agent_is_allowed_propose_the_stored_author_snapshot_is_the_tokens_agent_label_c4()
-> Result<(), BoxError> {
    with_app(
        true,
        None,
        None,
        Some(AgentMode::Propose),
        async |app, harness, principal| {
            let (id, hash) = page_id_and_hash(&app).await?;
            let created = propose_edit(&app, &id, &hash, EDITED_BODY).await?;
            let status = created.status();
            let body = body_as_text(created).await?;
            assert_eq!(status, StatusCode::CREATED, "{body}");
            let row = single_proposal(harness)?;
            assert_eq!(row.author_issuer, "agent");
            let Principal::Agent(agent) = principal else {
                return Err("expected the fixture's agent principal".into());
            };
            assert_eq!(row.author_external_id, agent.token_id);
            assert_eq!(row.author_label, "ci");
            // The proposal stores the label when it is filed, so later revocation leaves it intact.
            harness.api_tokens.revoke(&agent.token_id)?;
            assert_eq!(single_proposal(harness)?.author_label, "ci");
            Ok(())
        },
    )
}

#[test]
fn enforced_reject_from_a_non_admin_editor_is_denied_from_an_admin_is_allowed()
-> Result<(), BoxError> {
    with_app(
        true,
        Some(Principal::Human(Human {
            issuer: "builtin".to_owned(),
            external_id: "editor".to_owned(),
        })),
        Some(Role::Editor),
        None,
        async |app, _, _| {
            let (id, hash) = page_id_and_hash(&app).await?;
            let proposal = propose_edit(&app, &id, &hash, EDITED_BODY).await?;
            let body = body_as_text(proposal).await?;
            let proposal_id = primitive_content(body.as_bytes(), &[], "id")?;
            // An editor can file an edit but approving or rejecting it is reserved for admins.
            let rejected = post_json(
                &app,
                &format!("/api/v1/changes/{proposal_id}/reject"),
                json!({}),
            )
            .await?;
            assert_eq!(rejected.status(), StatusCode::FORBIDDEN);
            Ok(())
        },
    )?;
    with_app(
        true,
        Some(Principal::Human(Human {
            issuer: "builtin".to_owned(),
            external_id: "admin".to_owned(),
        })),
        Some(Role::Admin),
        None,
        async |app, harness, _| {
            let (id, hash) = page_id_and_hash(&app).await?;
            harness.builder.rebuild()?;
            let proposal = propose_edit(&app, &id, &hash, EDITED_BODY).await?;
            let body = body_as_text(proposal).await?;
            let proposal_id = primitive_content(body.as_bytes(), &[], "id")?;
            let rejected = post_json(
                &app,
                &format!("/api/v1/changes/{proposal_id}/reject"),
                json!({"comment": "no"}),
            )
            .await?;
            assert_eq!(rejected.status(), StatusCode::OK);
            Ok(())
        },
    )
}

#[test]
fn off_mode_e1_a_no_credential_anonymous_propose_succeeds_and_stores_the_synthetic_anonymous_author_snapshot()
-> Result<(), BoxError> {
    with_app(
        false,
        Some(Principal::Anonymous),
        None,
        None,
        async |app, harness, _| {
            let (id, hash) = page_id_and_hash(&app).await?;
            let created = propose_edit(&app, &id, &hash, EDITED_BODY).await?;
            assert_eq!(created.status(), StatusCode::CREATED);
            let row = single_proposal(harness)?;
            // The required author columns carry the synthetic local identity for anonymous writes.
            assert_eq!(row.author_issuer, "anonymous");
            assert_eq!(row.author_external_id, "local");
            assert_eq!(row.author_label, "anonymous");
            Ok(())
        },
    )
}
