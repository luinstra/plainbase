//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/WriteAuthzOrderAndAuditOnceTest.kt`.
//!
//! In enforced mode an invalid root slug can be refused during parsing. Registration and page
//! ownership are resolved after authorization so a denial cannot reveal either.

use std::collections::HashSet;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use axum::{Router, body::Body};
use http::{Request, StatusCode, header};
use plainbase_domain::content::TreePath;
use plainbase_domain::page::{PageId, PageIdError};
use plainbase_domain::principal::{Agent, Principal};
use plainbase_domain::repository::{AgentMode, AuditRepository};
use plainbase_domain::root::{HistoryMode, Root, RootName, RootNameError, RootedPath};
use plainbase_domain::service::{AbsenceClassifier, PageRootResolver};
use plainbase_http::{PrincipalExtraction, Resolved};
use plainbase_testkit::{allow_all_policies, with_temp_tree, write_page};
use tower::ServiceExt;

pub mod support;
use support::ambiguous_id_map::AmbiguousIdMap;
use support::rest::BoxError;
use support::rest_module::rest_module_client;
use support::rest_multiroot::{
    MultiRootRestHarness, MultiRootRestOptions, finish_rest_fixture, test_root,
};

pub const DUP_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
pub const MAIN: RootName = RootName::PRIMARY;
pub const MARKDOWN: &str = "text/markdown";
pub const DUMMY_IF_MATCH: &str = concat!(
    "\"sha256:",
    "0000000000000000000000000000000000000000000000000000000000000000",
    "\""
);

const ORIGINAL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/write-authz-order-and-audit-once/a.md"
));
const UNCHANGED_HEADING: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/write-authz-order-and-audit-once/heading-only.md"
));
const EDITED: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/write-authz-order-and-audit-once/edited.md"
));
const GHOST_PROPOSAL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/write-authz-order-and-audit-once/ghost-proposal.json"
));

pub fn id() -> Result<PageId, PageIdError> {
    PageId::require(DUP_ID)
}

pub fn notes() -> Result<RootName, RootNameError> {
    RootName::require("notes")
}

pub fn one_root<T>(block: impl FnOnce(&Path) -> Result<T, BoxError>) -> Result<T, BoxError> {
    with_temp_tree(
        |parent| write_page(parent, "main-root/a.md", ORIGINAL).map_err(Into::into),
        |parent| block(&parent.join("main-root")),
    )
}

pub fn two_roots<T>(
    block: impl FnOnce(&Path, &Path) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    one_root(|main_dir| {
        let notes_dir = main_dir.with_file_name("notes-root");
        fs::create_dir(&notes_dir)?;
        block(main_dir, &notes_dir)
    })
}

fn enforced_rest<T>(
    roots: Vec<Root>,
    mut options: MultiRootRestOptions,
    block: impl AsyncFnOnce(Router, &MultiRootRestHarness) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    options.enforced = true;
    let mut harness = MultiRootRestHarness::new(roots)?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let client = rest_module_client(harness.boot(options)?)?;
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(block(client, &harness))
    }));
    // Join the request runtime before closing the harness databases, including on unwind.
    finish_rest_fixture(outcome, [harness.close()])
}

#[test]
fn denied_anonymous_naming_root_ghost_gets_401_deferred_registration_never_404_invalid_root()
-> Result<(), BoxError> {
    one_root(|main_dir| {
        enforced_rest(
            vec![test_root("docs", main_dir, true, HistoryMode::Off)?],
            MultiRootRestOptions::default(),
            async |client, harness| {
                let page = format!("/api/v1/pages/{DUP_ID}");
                let requests = [
                    Request::get(format!("{page}?root=ghost")).body(Body::empty())?,
                    Request::get(format!("{page}/history?root=ghost")).body(Body::empty())?,
                    Request::put(format!("{page}?root=ghost"))
                        .header(header::CONTENT_TYPE, MARKDOWN)
                        .header(header::IF_MATCH, DUMMY_IF_MATCH)
                        .body(Body::from(UNCHANGED_HEADING))?,
                    Request::post(format!("{page}/assets?filename=x.png&root=ghost"))
                        .body(Body::from(vec![0; 3]))?,
                    Request::post("/api/v1/changes")
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(GHOST_PROPOSAL))?,
                ];
                assert_eq!(requests.len(), 5);
                for request in requests {
                    let clue = format!("{} {}", request.method(), request.uri());
                    assert_eq!(
                        client.clone().oneshot(request).await?.status(),
                        StatusCode::UNAUTHORIZED,
                        "{clue}"
                    );
                }
                // Read denials are unaudited. Each denied mutation contributes one decision.
                let rows = harness.audit().recent(50)?;
                let decisions: HashSet<_> = rows.iter().map(|row| row.decision.as_str()).collect();
                assert_eq!(decisions, HashSet::from(["denied"]));
                assert_eq!(rows.len(), 3);
                Ok(())
            },
        )
    })
}

#[test]
fn audits_exactly_once_a_degrading_agent_put_records_one_allowed_edit_row_the_inner_proposes_never_a_second_edit_page_row()
-> Result<(), BoxError> {
    one_root(|main_dir| {
        let caller = Arc::new(OnceLock::new());
        let current_caller = caller.clone();
        enforced_rest(
            vec![test_root("docs", main_dir, true, HistoryMode::Off)?],
            MultiRootRestOptions {
                // Resolve per request so the caller can be minted after the harness boots.
                extract: Some(Box::new(move |_, _| {
                    let principal = current_caller
                        .get()
                        .cloned()
                        .unwrap_or(Principal::Anonymous);
                    Ok(PrincipalExtraction::Resolved(Resolved::without_source(
                        principal,
                    )))
                })),
                ..MultiRootRestOptions::default()
            },
            async |client, harness| {
                let token = harness
                    .index()
                    .api_tokens
                    .mint("ci", AgentMode::Propose, None)?;
                caller
                    .set(Principal::Agent(Agent { token_id: token.id }))
                    .map_err(|_| "fixture caller already set")?;
                let snapshot = harness.builder().current();
                let base_hash = &snapshot
                    .by_path()
                    .get(&RootedPath {
                        root: MAIN,
                        path: TreePath::require("a.md")?,
                    })
                    .ok_or("fixture page missing from index")?
                    .content_hash;
                let put = Request::put(format!("/api/v1/pages/{DUP_ID}"))
                    .header(header::CONTENT_TYPE, MARKDOWN)
                    .header(header::IF_MATCH, format!("\"{base_hash}\""))
                    .body(Body::from(EDITED))?;
                assert_eq!(client.oneshot(put).await?.status(), StatusCode::ACCEPTED);

                // Only the chosen proposal branch should audit. A page pre-gate adds a second row.
                let rows = harness.audit().recent(50)?;
                assert_eq!(rows.len(), 1, "{rows:?}");
                assert_eq!(rows[0].action, "EDIT");
                assert_eq!(rows[0].resource, "docs:proposal");
                assert_eq!(rows[0].decision, "allowed");
                Ok(())
            },
        )
    })
}

#[test]
fn a_malformed_root_slug_is_answered_pre_auth_400_invalid_root_the_sole_exception()
-> Result<(), BoxError> {
    one_root(|main_dir| {
        enforced_rest(
            vec![test_root("docs", main_dir, true, HistoryMode::Off)?],
            MultiRootRestOptions::default(),
            async |client, _| {
                let get =
                    Request::get(format!("/api/v1/pages/{DUP_ID}?root=a/b")).body(Body::empty())?;
                assert_eq!(client.oneshot(get).await?.status(), StatusCode::BAD_REQUEST);
                Ok(())
            },
        )
    })
}

#[test]
fn a_denied_bare_put_of_a_fake_ambiguous_id_is_401_never_409_auth_gate_before_the_ambiguity_throw()
-> Result<(), BoxError> {
    two_roots(|main_dir, notes_dir| {
        let id = id()?;
        let notes = notes()?;
        let resolver_notes = notes.clone();
        enforced_rest(
            vec![
                test_root("docs", main_dir, true, HistoryMode::Off)?,
                test_root("notes", notes_dir, true, HistoryMode::Off)?,
            ],
            MultiRootRestOptions {
                resolver_factory: Some(Box::new(move |index| {
                    let roots = [MAIN, resolver_notes];
                    let policies = allow_all_policies(roots.iter().cloned());
                    Arc::new(PageRootResolver::new(
                        Arc::new(AmbiguousIdMap::new(
                            index.id_map.clone(),
                            id,
                            roots.into(),
                            vec![],
                        )),
                        index.root_registry.clone(),
                        policies,
                    ))
                })),
                absence_factory: Some(Box::new(move |index| {
                    let roots = [MAIN, notes];
                    let policies = allow_all_policies(roots.iter().cloned());
                    Arc::new(AbsenceClassifier::new(
                        Arc::new(AmbiguousIdMap::new(
                            index.id_map.clone(),
                            id,
                            roots.into(),
                            vec![],
                        )),
                        policies,
                    ))
                })),
                ..MultiRootRestOptions::default()
            },
            async |client, _| {
                let put = Request::put(format!("/api/v1/pages/{DUP_ID}"))
                    .header(header::CONTENT_TYPE, MARKDOWN)
                    .header(header::IF_MATCH, DUMMY_IF_MATCH)
                    .body(Body::from(UNCHANGED_HEADING))?;
                assert_eq!(
                    client.oneshot(put).await?.status(),
                    StatusCode::UNAUTHORIZED
                );
                Ok(())
            },
        )
    })
}
