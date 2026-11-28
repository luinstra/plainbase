//! Port of server/src/test/kotlin/com/plainbase/frameworks/ktor/RootPinRestTest.kt.
//!
//! An injected identity map models a cross-root move window the real uniqueness constraint
//! prevents the fixture from creating. Bare reads consult durable claims first, pinned reads
//! can serve a coherent snapshot hit, and pinned writes validate the durable owner after policy.

use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use axum::Router;
use axum::body::Body;
use axum::response::Response;
use http::request::Builder;
use http::{Method, Request, StatusCode, header};
use plainbase_domain::{
    content::TreePath,
    page::{IndexedPage, PageId},
    principal::{Agent, Principal},
    repository::{AgentMode, IdMapRepository},
    root::{HistoryMode, Root, RootName, RootedPath},
    service::{AbsenceClassifier, CommitGlob, PageRootResolver},
};
use plainbase_http::RouteParts;
use plainbase_testkit::{IndexHarness, allow_all_policies, write_page};
use tower::ServiceExt;

use crate::rest_golden::{field, primitive_content, request, response_json};
use crate::support::ambiguous_id_map::{AmbiguousIdMap, RacingUnbindIdMap, RootedUnbindRaceIdMap};
use crate::support::liveness::{REQUEST_DEADLINE, request_watchdog, runtime};
use crate::support::rest::{BoxError, fixed_principal};
use crate::support::rest_module::rest_module_client;
use crate::support::rest_multiroot::{
    IndexFixtureFactory, MultiRootRestHarness, MultiRootRestOptions, finish_rest_fixture, test_root,
};

pub const DUP_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/root-pin-rest/page.md"
));
const EDIT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/root-pin-rest/edit.md"
));
const READ_PINS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/root-pin-rest/read-pins.tsv"
));
const PAGE_PATH: &str = "guides/a.md";

pub fn two_roots<T>(
    block: impl FnOnce(&Path, &Path) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    let parent = tempfile::Builder::new().prefix("pb-rootpin").tempdir()?;
    let main = parent.path().join("main-root");
    let notes = parent.path().join("notes-root");
    fs::create_dir(&main)?;
    fs::create_dir(&notes)?;
    block(&main, &notes)
}

pub fn seed_with_id(root: &Path, relative_path: &str, title: &str) -> Result<(), BoxError> {
    let source = PAGE.replace("{{id}}", DUP_ID).replace("{{title}}", title);
    Ok(write_page(root, relative_path, &source)?)
}

// Both factories report the same displaced owner so the resolver and absence check agree.
pub fn fake_factory_resolver(
    id: PageId,
    live_roots: Vec<RootName>,
) -> IndexFixtureFactory<PageRootResolver> {
    Box::new(move |index| {
        Arc::new(PageRootResolver::new(
            Arc::new(AmbiguousIdMap::new(
                index.id_map.clone(),
                id,
                live_roots,
                Vec::new(),
            )),
            index.root_registry.clone(),
            index.policies.clone(),
        ))
    })
}

pub fn fake_factory_absence(
    id: PageId,
    live_roots: Vec<RootName>,
) -> IndexFixtureFactory<AbsenceClassifier> {
    Box::new(move |index| {
        Arc::new(AbsenceClassifier::new(
            Arc::new(AmbiguousIdMap::new(
                index.id_map.clone(),
                id,
                live_roots,
                Vec::new(),
            )),
            index.policies.clone(),
        ))
    })
}

pub async fn error_code(response: Response) -> Result<String, BoxError> {
    let body = response_json(response).await?;
    primitive_content(field(field(&body, "error")?, "code")?)
}

pub fn base_hash_of(
    harness: &MultiRootRestHarness,
    root: &str,
    rel: &str,
) -> Result<String, BoxError> {
    Ok(snapshot_page(harness, root, rel)?.content_hash.clone())
}

pub fn snapshot_page(
    harness: &MultiRootRestHarness,
    root: &str,
    rel: &str,
) -> Result<Arc<IndexedPage>, BoxError> {
    let target = RootedPath {
        root: RootName::require(root)?,
        path: TreePath::require(rel)?,
    };
    let index = harness.builder().current();
    index
        .by_path()
        .get(&target)
        .cloned()
        .ok_or_else(|| format!("No snapshot page at {root}/{rel}").into())
}

pub fn with_liveness_roots<T>(
    roots: Vec<Root>,
    options: MultiRootRestOptions,
    prepare: impl FnOnce(RouteParts, &MultiRootRestHarness) -> Result<RouteParts, BoxError>,
    block: impl AsyncFnOnce(Router, &MultiRootRestHarness) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    let mut harness = MultiRootRestHarness::new(roots)?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let parts = harness.boot(options)?;
        let client = rest_module_client(prepare(parts, &harness)?)?;
        runtime().block_on(block(client, &harness))
    }));
    // Join request work before closing the databases, including on unwind.
    finish_rest_fixture(outcome, [harness.close()])
}

// A single in-process request exposes the first response, including redirects.
pub async fn request_with_body(
    client: &Router,
    request: Builder,
    body: impl Into<Body>,
) -> Result<Response, BoxError> {
    let request = request.body(body.into())?;
    Ok(request_watchdog(client.clone().oneshot(request), REQUEST_DEADLINE).await??)
}

fn with_pin_world(
    seed_root: Option<RootName>,
    mut options: MultiRootRestOptions,
    commit_glob: Option<&str>,
    block: impl AsyncFnOnce(Router, &MultiRootRestHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    two_roots(|main, notes| {
        let extra = RootName::require("notes")?;
        if let Some(root) = seed_root {
            let dir = if root == extra { notes } else { main };
            seed_with_id(dir, PAGE_PATH, "A")?;
        }
        if let Some(glob) = commit_glob {
            options.globs = vec![CommitGlob::parse(glob, RootName::PRIMARY)?];
            options.enforced = true;
        }
        with_liveness_roots(
            vec![
                test_root("docs", main, true, HistoryMode::Off)?,
                test_root(extra.value(), notes, true, HistoryMode::Off)?,
            ],
            options,
            |parts, harness| {
                let Some(_) = commit_glob else {
                    return Ok(parts);
                };
                let token = harness
                    .index()
                    .api_tokens
                    .mint("ci", AgentMode::Commit, None)?;
                Ok(parts.with_extract(fixed_principal(Principal::Agent(Agent {
                    token_id: token.id,
                }))))
            },
            block,
        )
    })
}

fn displaced_owner(root: RootName) -> Result<MultiRootRestOptions, BoxError> {
    let id = PageId::require(DUP_ID)?;
    Ok(MultiRootRestOptions {
        resolver_factory: Some(fake_factory_resolver(id, vec![root.clone()])),
        absence_factory: Some(fake_factory_absence(id, vec![root])),
        ..MultiRootRestOptions::default()
    })
}

fn racing_options<M: IdMapRepository + 'static>(
    new: fn(Arc<dyn IdMapRepository>, PageId, RootName) -> M,
) -> Result<MultiRootRestOptions, BoxError> {
    let id = PageId::require(DUP_ID)?;
    // Both readers must use one fake so its first read and recheck see different states.
    let shared = Arc::new(OnceLock::<Arc<M>>::new());
    let racing = move |index: &IndexHarness| -> Arc<dyn IdMapRepository> {
        shared
            .get_or_init(|| Arc::new(new(index.id_map.clone(), id, RootName::PRIMARY)))
            .clone()
    };
    let resolver_map = racing.clone();
    Ok(MultiRootRestOptions {
        resolver_factory: Some(Box::new(move |index| {
            let roots = index
                .root_registry
                .roots()
                .iter()
                .map(|root| root.name.clone());
            Arc::new(PageRootResolver::new(
                resolver_map(index),
                index.root_registry.clone(),
                allow_all_policies(roots),
            ))
        })),
        absence_factory: Some(Box::new(move |index| {
            Arc::new(AbsenceClassifier::new(
                racing(index),
                allow_all_policies([RootName::PRIMARY]),
            ))
        })),
        ..MultiRootRestOptions::default()
    })
}

async fn put_edit(client: &Router, query: &str, hash: &str) -> Result<Response, BoxError> {
    request_with_body(
        client,
        Request::put(format!("/api/v1/pages/{DUP_ID}{query}"))
            .header(header::CONTENT_TYPE, "text/markdown")
            .header(header::IF_MATCH, format!("\"{hash}\"")),
        EDIT.replace("{{id}}", DUP_ID),
    )
    .await
}

async fn assert_page_deleted(response: Response) -> Result<(), BoxError> {
    assert_eq!(
        response.status(),
        StatusCode::CONFLICT,
        "the page once existed"
    );
    let body = response_json(response).await?;
    let error = field(&body, "error")?;
    assert_eq!(primitive_content(field(error, "reason")?)?, "page_deleted");
    // The deleted page has no current content to return.
    for name in ["current_content", "current_hash", "current_path"] {
        assert_eq!(primitive_content(field(error, name)?)?, "null", "{name}");
    }
    Ok(())
}

#[test]
fn fixture_1_a_bare_read_is_503_resolve_id_map_first_sees_notes_the_page_is_under_main_limbo()
-> Result<(), BoxError> {
    with_pin_world(
        Some(RootName::PRIMARY),
        displaced_owner(RootName::require("notes")?)?,
        None,
        async |client, _| {
            let permalink = request(&client, Method::GET, &format!("/p/{DUP_ID}")).await?;
            assert_eq!(
                permalink.status(),
                StatusCode::SERVICE_UNAVAILABLE,
                "bare permalink /p/{{id}}"
            );
            let rest = request(&client, Method::GET, &format!("/api/v1/pages/{DUP_ID}")).await?;
            assert_eq!(
                rest.status(),
                StatusCode::SERVICE_UNAVAILABLE,
                "bare REST /api/v1/pages/{{id}}"
            );
            Ok(())
        },
    )
}

#[test]
fn fixture_1_b_pinned_read_root_docs_is_200_coherent_stale_snapshot_hit_no_durable_check()
-> Result<(), BoxError> {
    with_pin_world(
        Some(RootName::PRIMARY),
        displaced_owner(RootName::require("notes")?)?,
        None,
        async |client, _| {
            let response = request(
                &client,
                Method::GET,
                &format!("/api/v1/pages/{DUP_ID}?root=docs"),
            )
            .await?;
            assert_eq!(response.status(), StatusCode::OK);
            Ok(())
        },
    )
}

#[test]
fn fixture_1_c_pinned_write_root_docs_non_owner_is_404_durable_validate_fails_blind_one_main_would_200()
-> Result<(), BoxError> {
    with_pin_world(
        Some(RootName::PRIMARY),
        displaced_owner(RootName::require("notes")?)?,
        None,
        async |client, harness| {
            let hash = base_hash_of(harness, "docs", PAGE_PATH)?;
            let response = put_edit(&client, "?root=docs", &hash).await?;
            // Trusting the pin alone would edit the stale snapshot page in docs.
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            Ok(())
        },
    )
}

#[test]
fn fixture_1_c_agent_a_commit_agents_pinned_write_also_durable_validates_the_owner()
-> Result<(), BoxError> {
    with_pin_world(
        Some(RootName::PRIMARY),
        displaced_owner(RootName::require("notes")?)?,
        Some("guides/**"),
        async |client, harness| {
            let hash = base_hash_of(harness, "docs", PAGE_PATH)?;
            let target = harness
                .registry()
                .primary()
                .local_path()
                .ok_or("missing local primary root")?
                .join(PAGE_PATH);
            let original = fs::read_to_string(&target)?;
            let response = put_edit(&client, "?root=docs", &hash).await?;
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            assert_eq!(fs::read_to_string(&target)?, original);
            Ok(())
        },
    )
}

#[test]
fn fixture_2_d_pinned_write_root_docs_durable_owner_snapshot_lags_is_503_absence_unverified()
-> Result<(), BoxError> {
    with_pin_world(
        Some(RootName::require("notes")?),
        displaced_owner(RootName::PRIMARY)?,
        None,
        async |client, harness| {
            let hash = base_hash_of(harness, "notes", PAGE_PATH)?;
            let response = put_edit(&client, "?root=docs", &hash).await?;
            // A snapshot lookup by bare ID would see the page in notes and mask unverified absence in docs.
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
            Ok(())
        },
    )
}

#[test]
fn fixture_3_e_a_bare_write_that_loses_the_unbind_race_is_409_page_deleted_not_404_both_arms_agree()
-> Result<(), BoxError> {
    with_pin_world(
        None,
        racing_options(RacingUnbindIdMap::new)?,
        None,
        async |client, _| {
            let hash = format!("sha256:{}", "0".repeat(64));
            // A live claimant disappears before the absence check. The tombstone makes this a deletion conflict.
            assert_page_deleted(put_edit(&client, "", &hash).await?).await
        },
    )
}

#[test]
fn fixture_3_e_agent_a_commit_agents_bare_write_rechecks_a_live_claimant_that_became_a_tombstone()
-> Result<(), BoxError> {
    with_pin_world(
        None,
        racing_options(RacingUnbindIdMap::new)?,
        Some("**"),
        async |client, _| {
            let hash = format!("sha256:{}", "0".repeat(64));
            assert_page_deleted(put_edit(&client, "", &hash).await?).await
        },
    )
}

#[test]
fn fixture_4_f_a_rooted_get_p_docs_x_that_loses_the_unbind_race_is_410_retired_never_404()
-> Result<(), BoxError> {
    with_pin_world(
        None,
        racing_options(RootedUnbindRaceIdMap::new)?,
        None,
        async |client, _| {
            // The initial lookup sees a live binding. Only the later claimant read sees its tombstone.
            let response = request(&client, Method::GET, &format!("/p/docs/{DUP_ID}")).await?;
            assert_eq!(response.status(), StatusCode::GONE);
            Ok(())
        },
    )
}

#[test]
fn read_root_pins_main_200_notes_non_owner_404_ghost_404_a_b_malformed_400() -> Result<(), BoxError>
{
    with_pin_world(
        Some(RootName::PRIMARY),
        MultiRootRestOptions::default(),
        None,
        async |client, _| {
            assert_eq!(READ_PINS.lines().count(), 4);
            for row in READ_PINS.lines() {
                let (root, status) = row
                    .split_once('\t')
                    .ok_or("missing root or status in pin fixture")?;
                let response = request(
                    &client,
                    Method::GET,
                    &format!("/api/v1/pages/{DUP_ID}?root={root}"),
                )
                .await?;
                assert_eq!(
                    response.status(),
                    status.parse::<StatusCode>()?,
                    "root={root}"
                );
            }
            Ok(())
        },
    )
}

#[test]
fn a_repeated_root_is_400_invalid_root_the_disambiguation_surface_never_silently_picks_one_of_two_pins()
-> Result<(), BoxError> {
    with_pin_world(
        Some(RootName::PRIMARY),
        MultiRootRestOptions::default(),
        None,
        async |client, _| {
            // Both roots are legal and the first owns the page, so taking the first would answer 200.
            let response = request(
                &client,
                Method::GET,
                &format!("/api/v1/pages/{DUP_ID}?root=docs&root=notes"),
            )
            .await?;
            assert_eq!(response.status(), StatusCode::BAD_REQUEST);
            assert_eq!(error_code(response).await?, "invalid_root");
            Ok(())
        },
    )
}
