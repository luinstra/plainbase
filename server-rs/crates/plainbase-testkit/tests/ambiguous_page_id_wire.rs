//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/AmbiguousPageIdWireTest.kt`.
//!
//! The durable database makes IDs unique. A fake identity map supplies multiple live or retired
//! roots for one ID so the real REST and permalink routes can exercise their ambiguity answers.

use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;

use axum::{
    Router,
    body::{Body, to_bytes},
    response::Response,
};
use http::{HeaderValue, Method, Request, StatusCode, header};
use plainbase_domain::kt;
use plainbase_domain::page::PageId;
use plainbase_domain::principal::{Agent, Principal};
use plainbase_domain::root::{HistoryMode, RootName};
use plainbase_domain::service::{AbsenceClassifier, PageRootResolver};
use serde_json::{Map, Value};
use tower::ServiceExt;

#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;
use read_assertions::primitive_content;
use support::ambiguous_id_map::AmbiguousIdMap;
use support::rest::{BoxError, PrincipalOverride, fixed_principal};
use support::rest_module::rest_module_client;
use support::rest_multiroot::{
    IndexFixtureFactory, MultiRootRestHarness, MultiRootRestOptions, finish_rest_fixture, test_root,
};

pub const DUP_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
pub const MAIN: RootName = RootName::PRIMARY;
pub const NOTES: &str = "notes";
pub const BODY_OF: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/ambiguous-page-id-wire/page.md"
));
const QUERY_PIN_SURFACES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/ambiguous-page-id-wire/query-pin-surfaces.tsv"
));
const EDIT_PROPOSAL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/ambiguous-page-id-wire/edit-proposal.json"
));

pub fn zero_hash() -> String {
    format!("sha256:{}", "0".repeat(64))
}

/// The same path supplies the request target and the expected candidate URL.
#[derive(Debug)]
pub struct QueryPinSurface {
    pub label: &'static str,
    pub path: String,
    method: Method,
}

impl QueryPinSurface {
    /// Keep a caller's existing query when appending its root pin.
    pub fn pin_separator(&self) -> char {
        if self.path.contains('?') { '&' } else { '?' }
    }

    pub async fn issue(&self, client: &Router, path: &str) -> Result<Response, BoxError> {
        let request = Request::builder().method(self.method.clone()).uri(path);
        let request = match self.method {
            Method::PUT => request
                .header(header::CONTENT_TYPE, "text/markdown")
                .header(header::IF_MATCH, format!("\"{}\"", zero_hash()))
                .body(Body::from(BODY_OF))?,
            Method::POST => request.body(Body::from([1_u8, 2, 3].as_slice()))?,
            _ => request.body(Body::empty())?,
        };
        Ok(client.clone().oneshot(request).await?)
    }
}

/// Each endpoint resolves the ID separately, so each 409 must name the endpoint that received it.
/// The diff's own query must survive the retry URL, and its hexadecimal refs pass validation
/// before the resolver returns the ambiguity.
pub fn query_pin_surfaces() -> Result<Vec<QueryPinSurface>, BoxError> {
    let surfaces = QUERY_PIN_SURFACES
        .lines()
        .map(|line| {
            let mut fields = line.splitn(3, '\t');
            let (Some(label), Some(method)) = (fields.next(), fields.next()) else {
                return Err("expected a label and method".into());
            };
            let suffix = fields.next().unwrap_or_default();
            Ok(QueryPinSurface {
                label,
                path: format!("/api/v1/pages/{DUP_ID}{suffix}"),
                method: Method::from_bytes(method.as_bytes())?,
            })
        })
        .collect::<Result<Vec<_>, BoxError>>()?;
    assert_eq!(surfaces.len(), 8);
    Ok(surfaces)
}

pub fn two_roots<T>(
    block: impl FnOnce(&Path, &Path) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    let parent = tempfile::Builder::new().prefix("pb-ambig").tempdir()?;
    let main = parent.path().join("main-root");
    let notes = parent.path().join("notes-root");
    fs::create_dir(&main)?;
    fs::create_dir(&notes)?;
    block(&main, &notes)
}

pub fn resolver_for(
    id: PageId,
    live: Vec<RootName>,
    retired: Vec<RootName>,
) -> IndexFixtureFactory<PageRootResolver> {
    Box::new(move |index| {
        Arc::new(PageRootResolver::new(
            Arc::new(AmbiguousIdMap::new(index.id_map.clone(), id, live, retired)),
            index.root_registry.clone(),
            index.policies.clone(),
        ))
    })
}

pub fn absence_for(id: PageId, live: Vec<RootName>) -> IndexFixtureFactory<AbsenceClassifier> {
    Box::new(move |index| {
        Arc::new(AbsenceClassifier::new(
            Arc::new(AmbiguousIdMap::new(
                index.id_map.clone(),
                id,
                live,
                Vec::new(),
            )),
            index.policies.clone(),
        ))
    })
}

/// Ambiguity uses the same wrapped error object as other REST refusals.
pub async fn error_body(response: Response) -> Result<Map<String, Value>, BoxError> {
    let text = if response.headers().contains_key(header::CONTENT_TYPE) {
        read_assertions::body_as_text(response).await?
    } else {
        kt::decode_to_string(&to_bytes(response.into_body(), usize::MAX).await?)
    };
    let mut body: Map<String, Value> = serde_json::from_str(&text)?;
    match body.remove("error") {
        Some(Value::Object(error)) => Ok(error),
        _ => Err("expected an error object".into()),
    }
}

fn with_ambiguous_id(
    live: Vec<RootName>,
    retired: Vec<RootName>,
    extract: Option<PrincipalOverride>,
    block: impl AsyncFnOnce(Router) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let id = PageId::require(DUP_ID)?;
    two_roots(|main_dir, notes_dir| {
        let mut harness = MultiRootRestHarness::new(vec![
            test_root("docs", main_dir, true, HistoryMode::Off)?,
            test_root(NOTES, notes_dir, true, HistoryMode::Off)?,
        ])?;
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let parts = harness.boot(MultiRootRestOptions {
                resolver_factory: Some(resolver_for(id, live.clone(), retired)),
                absence_factory: Some(absence_for(id, live)),
                extract,
                ..MultiRootRestOptions::default()
            })?;
            let client = rest_module_client(parts)?;
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(block(client))
        }));
        // Request work must finish before the fixture closes its databases, even on assertion unwind.
        finish_rest_fixture(outcome, [harness.close()])
    })
}

fn candidates(body: &Map<String, Value>) -> impl Iterator<Item = &Map<String, Value>> {
    body["candidates"]
        .as_array()
        .expect("candidate array")
        .iter()
        .map(|candidate| candidate.as_object().expect("candidate object"))
}

fn assert_query_pin_surface(label: &str) -> Result<(), BoxError> {
    let surface = query_pin_surfaces()?
        .into_iter()
        .find(|surface| surface.label == label)
        .ok_or_else(|| format!("missing query-pin fixture for {label}"))?;
    with_ambiguous_id(
        vec![RootName::require(NOTES)?, MAIN],
        Vec::new(),
        None,
        async |client| {
            let response = surface.issue(&client, &surface.path).await?;
            assert_eq!(response.status(), StatusCode::CONFLICT);
            assert_eq!(
                response.headers().get(header::CACHE_CONTROL),
                Some(&HeaderValue::from_static("no-store")),
                "ambiguity can disappear as soon as a duplicate is resolved"
            );
            let body = error_body(response).await?;
            assert_eq!(primitive_content(&body["code"]), "ambiguous_page_id");
            // The diagnostic names the caller's ID, which also appears in the candidate URLs.
            let message = primitive_content(&body["message"]);
            assert!(message.contains(DUP_ID), "{message}");
            let roots: Vec<_> = candidates(&body)
                .map(|candidate| primitive_content(&candidate["root"]))
                .collect();
            assert_eq!(roots, ["docs", "notes"]);
            let urls: Vec<_> = candidates(&body)
                .map(|candidate| primitive_content(&candidate["url"]).into_owned())
                .collect();
            let separator = surface.pin_separator();
            let path = &surface.path;
            assert_eq!(
                urls,
                [
                    format!("{path}{separator}root=docs"),
                    format!("{path}{separator}root=notes"),
                ],
                "the retry URL must name the endpoint the caller actually hit"
            );
            Ok(())
        },
    )
}

mod query_pin_cases {
    use super::*;

    macro_rules! query_pin_tests {
        ($($test:ident => $label:literal),+ $(,)?) => {
            $(
                #[test]
                fn $test() -> Result<(), BoxError> {
                    assert_query_pin_surface($label)
                }
            )+
        };
    }

    query_pin_tests! {
        get_page_json_an_ambiguous_id_409_ambiguous_page_id_naming_this_endpoints_retry_urls => "GET page (json)",
        get_page_html_an_ambiguous_id_409_ambiguous_page_id_naming_this_endpoints_retry_urls => "GET page html",
        get_page_metadata_an_ambiguous_id_409_ambiguous_page_id_naming_this_endpoints_retry_urls => "GET page metadata",
        get_validate_links_an_ambiguous_id_409_ambiguous_page_id_naming_this_endpoints_retry_urls => "GET validate-links",
        get_history_an_ambiguous_id_409_ambiguous_page_id_naming_this_endpoints_retry_urls => "GET history",
        get_diff_an_ambiguous_id_409_ambiguous_page_id_naming_this_endpoints_retry_urls => "GET diff",
        put_page_human_an_ambiguous_id_409_ambiguous_page_id_naming_this_endpoints_retry_urls => "PUT page (human)",
        post_asset_upload_an_ambiguous_id_409_ambiguous_page_id_naming_this_endpoints_retry_urls => "POST asset upload",
    }
}

#[test]
fn the_agent_put_of_an_ambiguous_id_409_a_separate_facade_arm_from_the_human_put_so_it_is_pinned_separately()
-> Result<(), BoxError> {
    // Agent PUT exercises the agent policy lookup before ambiguity is handled on the bare resource.
    with_ambiguous_id(
        vec![RootName::require(NOTES)?, MAIN],
        Vec::new(),
        Some(Box::new(fixed_principal(Principal::Agent(Agent {
            token_id: "pb-test-token".to_owned(),
        })))),
        async |client| {
            let request = Request::put(format!("/api/v1/pages/{DUP_ID}"))
                .header(header::CONTENT_TYPE, "text/markdown")
                .header(header::IF_MATCH, format!("\"{}\"", zero_hash()))
                .body(Body::from(BODY_OF))?;
            let response = client.oneshot(request).await?;
            assert_eq!(response.status(), StatusCode::CONFLICT);
            let body = error_body(response).await?;
            assert_eq!(primitive_content(&body["code"]), "ambiguous_page_id");
            Ok(())
        },
    )
}

#[test]
fn post_changes_edit_of_an_ambiguous_id_409_naming_the_body_field_with_no_retry_url()
-> Result<(), BoxError> {
    with_ambiguous_id(
        vec![RootName::require(NOTES)?, MAIN],
        Vec::new(),
        None,
        async |client| {
            let request = Request::post("/api/v1/changes")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(EDIT_PROPOSAL.trim_end_matches('\n')))?;
            let response = client.oneshot(request).await?;
            assert_eq!(response.status(), StatusCode::CONFLICT);
            let body = error_body(response).await?;
            assert_eq!(primitive_content(&body["code"]), "ambiguous_page_id");
            // A query retry URL would send callers to a pin this endpoint reads from the body.
            for candidate in candidates(&body) {
                assert_eq!(candidate.get("url"), Some(&Value::Null));
            }
            let message = primitive_content(&body["message"]);
            assert!(
                message.contains("\"root\" field in your request body"),
                "{message}"
            );
            Ok(())
        },
    )
}

async fn bare_permalink(client: &Router, accept: Option<&str>) -> Result<Response, BoxError> {
    let mut request = Request::get(format!("/p/{DUP_ID}"));
    if let Some(accept) = accept {
        request = request.header(header::ACCEPT, accept);
    }
    Ok(client.clone().oneshot(request.body(Body::empty())?).await?)
}

#[test]
fn bare_permalink_p_id_of_an_ambiguous_live_id_300_one_link_per_candidate_rank_order()
-> Result<(), BoxError> {
    with_ambiguous_id(
        vec![RootName::require(NOTES)?, MAIN],
        Vec::new(),
        None,
        async |client| {
            for accept in [None, Some("text/markdown")] {
                let response = bare_permalink(&client, accept).await?;
                assert_eq!(
                    response.status(),
                    StatusCode::MULTIPLE_CHOICES,
                    "{accept:?}"
                );
                let links = response
                    .headers()
                    .get_all(header::LINK)
                    .iter()
                    .map(HeaderValue::to_str)
                    .collect::<Result<Vec<_>, _>>()?;
                assert_eq!(
                    links,
                    [
                        format!("</p/docs/{DUP_ID}>; rel=\"alternate\""),
                        format!("</p/notes/{DUP_ID}>; rel=\"alternate\""),
                    ],
                    "{accept:?}"
                );
                assert_eq!(
                    response.headers().get(header::CACHE_CONTROL),
                    Some(&HeaderValue::from_static("no-store")),
                    "a transient 300 is otherwise heuristically cacheable ({accept:?})"
                );
                // The permalink shares the REST envelope but offers alternate permalinks.
                let body = error_body(response).await?;
                assert_eq!(primitive_content(&body["code"]), "ambiguous_page_id");
                let urls: Vec<_> = candidates(&body)
                    .map(|candidate| primitive_content(&candidate["url"]).into_owned())
                    .collect();
                assert_eq!(
                    urls,
                    [format!("/p/docs/{DUP_ID}"), format!("/p/notes/{DUP_ID}")],
                    "{accept:?}"
                );
            }
            Ok(())
        },
    )
}

#[test]
fn bare_permalink_p_id_of_an_ambiguous_retired_id_300_the_tombstone_disambiguation()
-> Result<(), BoxError> {
    with_ambiguous_id(
        Vec::new(),
        vec![RootName::require(NOTES)?, MAIN],
        None,
        async |client| {
            for accept in [None, Some("text/markdown")] {
                let response = bare_permalink(&client, accept).await?;
                assert_eq!(
                    response.status(),
                    StatusCode::MULTIPLE_CHOICES,
                    "the caller must choose which tombstone to follow ({accept:?})"
                );
            }
            Ok(())
        },
    )
}
