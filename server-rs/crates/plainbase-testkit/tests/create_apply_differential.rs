//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/CreateApplyDifferentialTest.kt`.
//!
//! Direct creation and approval of a create proposal must write the same composed document.
//! Each flow needs its own empty root and the same initial ID so the created path is free and
//! the minted ID cannot account for a difference. The explicit type takes the stricter
//! header and body validation path and is checked with an independent YAML reader.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::response::Response;
use http::{Request, StatusCode, header};
use plainbase_domain::content::TreePath;
use plainbase_domain::kt::{Clock, SystemClock, decode_to_string};
use plainbase_domain::page::ProposalId;
use plainbase_domain::principal::{Agent, Human, Principal};
use plainbase_domain::repository::{AgentMode, ProposalRepository, Role, RoleRepository};
use plainbase_fs::LocalContentStore;
use plainbase_testkit::{IndexHarness, IndexHarnessOptions};
use serde_json::Value;
use tower::ServiceExt;

pub mod support;
use support::ids::TestIdProvider;
use support::okf_oracle::independent_header_type;
use support::rest::{BoxError, TestRouteOptions, fixed_principal, test_route_context};
use support::rest_module::rest_module_client;
use support::rest_multiroot::finish_rest_fixture;

const CREATE_BODIES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/create-apply-differential/create-bodies.jsonl"
));

fn with_flow<T>(
    prefix: &str,
    flow: impl AsyncFnOnce(&Path, &IndexHarness, &LocalContentStore) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    let root = tempfile::Builder::new().prefix(prefix).tempdir()?;
    let store = Arc::new(LocalContentStore::new(root.path().to_owned())?);
    let harness = IndexHarness::with_options(
        root.path(),
        IndexHarnessOptions {
            content_store: Some(store.clone()),
            ..IndexHarnessOptions::default()
        },
    )?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        harness.builder.rebuild()?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(flow(root.path(), &harness, &store))
    }));
    // The request runtime joins any blocking work before the harness closes its databases.
    finish_rest_fixture(outcome, [harness.close(), root.close().map_err(Into::into)])
}

fn context_for(harness: &IndexHarness, principal: Principal) -> Result<Router, BoxError> {
    // Reuse the real FTS provider the harness owns and closes. Empty globs make the COMMIT
    // agent take the proposal path for the same request the human can apply directly.
    rest_module_client(test_route_context(
        harness,
        harness.search_provider.clone(),
        TestRouteOptions {
            write_pipeline: Some(harness.write_pipeline(None, None, None)),
            id_provider: Some(Arc::new(TestIdProvider::new(1))),
            enforced: true,
            extract: Some(Box::new(fixed_principal(principal))),
            ..TestRouteOptions::default()
        },
    )?)
}

fn builtin(subject: &str) -> Principal {
    Principal::Human(Human {
        issuer: "builtin".into(),
        external_id: subject.into(),
    })
}

async fn post_create(client: Router, body: &'static str) -> Result<Response, BoxError> {
    let request = Request::post("/api/v1/pages")
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(body))?;
    Ok(client.oneshot(request).await?)
}

async fn expect_status(response: Response, expected: StatusCode) -> Result<Vec<u8>, BoxError> {
    let status = response.status();
    let body = to_bytes(response.into_body(), usize::MAX).await?;
    assert_eq!(status, expected, "{}", decode_to_string(&body));
    Ok(body.to_vec())
}

fn compare_create_flows(body: &'static str, kind: Option<&str>) -> Result<(), BoxError> {
    let created_path = TreePath::require("guides/diff-page.md")?;
    let direct = with_flow("plainbase-diff-a", async |_, harness, store| {
        harness
            .role_repository
            .upsert("builtin", "editor", Role::Editor, SystemClock.now())?;
        let editor = context_for(harness, builtin("editor"))?;
        expect_status(post_create(editor, body).await?, StatusCode::CREATED).await?;
        store
            .read(&created_path)?
            .ok_or_else(|| "directly created file is missing".into())
    })?;

    let applied = with_flow("plainbase-diff-b", async |root, harness, store| {
        harness
            .role_repository
            .upsert("builtin", "admin", Role::Admin, SystemClock.now())?;
        let agent = Principal::Agent(Agent {
            token_id: harness.api_tokens.mint("ci", AgentMode::Commit, None)?.id,
        });
        let agent_client = context_for(harness, agent)?;
        let response =
            expect_status(post_create(agent_client, body).await?, StatusCode::ACCEPTED).await?;
        let response: Value = serde_json::from_slice(&response)?;
        let proposal_id = response["proposal_id"]
            .as_str()
            .ok_or("missing proposal_id")?;
        let row = harness
            .proposal_repository
            .find_by_id(ProposalId::require(proposal_id)?)?
            .ok_or("missing create proposal")?;
        assert_eq!(row.proposed_content, direct);
        assert!(!root.join(created_path.value()).try_exists()?);

        // The approval uses the same repositories and writes the stored proposal bytes.
        let admin = context_for(harness, builtin("admin"))?;
        let request =
            Request::post(format!("/api/v1/changes/{proposal_id}/approve")).body(Body::empty())?;
        expect_status(admin.oneshot(request).await?, StatusCode::OK).await?;
        store
            .read(&created_path)?
            .ok_or_else(|| "approved file is missing".into())
    })?;

    assert_eq!(
        direct,
        applied,
        "direct={}\napply={}",
        decode_to_string(&direct),
        decode_to_string(&applied),
    );
    if let Some(kind) = kind {
        assert_eq!(independent_header_type(&applied)?, kind);
    }
    Ok(())
}

fn create_bodies() -> Result<[&'static str; 2], BoxError> {
    let bodies: Vec<_> = CREATE_BODIES.lines().collect();
    let count = bodies.len();
    bodies
        .try_into()
        .map_err(|_| format!("expected 2 create body fixture cases, got {count}").into())
}

#[test]
fn a_legacy_direct_post_create_and_degrade_approve_create_produce_byte_identical_on_disk_bytes()
-> Result<(), BoxError> {
    let [legacy, _] = create_bodies()?;
    compare_create_flows(legacy, None)
}

#[test]
fn a_reference_direct_post_create_and_degrade_approve_create_produce_byte_identical_on_disk_bytes()
-> Result<(), BoxError> {
    let [_, reference] = create_bodies()?;
    compare_create_flows(reference, Some("Reference"))
}
