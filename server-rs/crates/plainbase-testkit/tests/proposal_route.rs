//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/ProposalRouteTest.kt`.
//!
//! Exercises the real guarded proposal facade, proposal service, and index-backed base reader.
//! Covers the propose/list/get/reject round trip, reject request handling, target path resolution,
//! frozen diffs, live base drift, stale bases, and enforced refusal of a read-only agent.
//!
//! The invalid-request matrix checks all 15 status and code pairs and that no proposal is stored.
//!
//! Missing bytes under a live binding call for a retry. A premature stale-base response could send
//! the agent to re-read a missing base and propose against unrelated content. A proven absence or
//! a changed hash warrants stale-base instead.

use std::{collections::HashSet, fs, path::Path};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::response::Response;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use http::{Request, StatusCode, header};
use indexmap::IndexSet;
use plainbase_domain::content::TreePath;
use plainbase_domain::kt::{Clock, SystemClock};
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{
    AgentMode, RetirementRepository, Role, RoleRepository, UserRepository, UserRow,
};
use plainbase_domain::root::{AbsenceProof, AcceptedSource, BindingRef, RootName};
use plainbase_http::routes::{
    api_fallback_route, page_routes, proposal_routes, with_page_route_matching,
    with_proposal_history_route_matching,
};
use plainbase_http::{CSRF_HEADER, LocalAuthority, RouteParts, SESSION_COOKIE_NAME};
use plainbase_testkit::{with_temp_tree, write_page};
use serde_json::{Map, Value};
use tower::ServiceExt;

use rest::{BoxError, RestHarness, TestRouteOptions, rest_test};

#[path = "support/rest.rs"]
pub mod rest;

pub const JSON: &str = "application/json";
const CHANGES: &str = "/api/v1/changes";
const UNKNOWN_ID: &str = "01900000-0000-7000-9000-000000000099";
const INVALID_REQUEST: &str = "invalid_propose_request";
const DOC: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/proposal-route/doc.md"
));
const DOC_BODY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/proposal-route/doc-body.md"
));

pub fn mount_proposal_routes(parts: RouteParts) -> Router {
    let routes = proposal_routes()
        .merge(page_routes())
        .merge(api_fallback_route())
        .with_state(parts.seal());
    with_proposal_history_route_matching(with_page_route_matching(routes))
}

pub async fn body(response: Response) -> Result<Map<String, Value>, BoxError> {
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

fn primitive_boolean(value: &Value) -> Option<bool> {
    value.as_bool().or_else(|| match value.as_str()? {
        text if text.eq_ignore_ascii_case("true") => Some(true),
        text if text.eq_ignore_ascii_case("false") => Some(false),
        _ => None,
    })
}

/// Read the edit base through REST. The slug is root-relative, so include the fixture's only root.
pub async fn page(client: &Router, slug: &str) -> Result<(String, String), BoxError> {
    let response = client
        .clone()
        .oneshot(Request::get(format!("/api/v1/pages/by-path/docs/{slug}")).body(Body::empty())?)
        .await?;
    let body = body(response).await?;
    let id = body
        .get("id")
        .and_then(Value::as_str)
        .ok_or("page response lacks a string id")?;
    let hash = body
        .get("content_hash")
        .and_then(Value::as_str)
        .ok_or("page response lacks a string content_hash")?;
    Ok((id.to_owned(), hash.to_owned()))
}

pub fn propose_edit(id: &str, hash: &str, content: &str, rationale: Option<&str>) -> String {
    let content = json(content);
    let rationale = json(rationale.unwrap_or("tighten it"));
    format!(
        r#"{{"operation":"edit","page_id":"{id}","base_hash":"{hash}","proposed_content":{content},"rationale":{rationale}}}"#
    )
}

/// Escape quotes and newlines when embedding a string in the JSON request literal.
fn json(value: &str) -> String {
    serde_json::to_string(value).expect("serializing a string to JSON cannot fail")
}

fn proposal_test(
    path: &str,
    content: &str,
    block: impl AsyncFnOnce(Router, &RestHarness, &Path) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    proposal_test_with_routes(
        path,
        content,
        TestRouteOptions::default(),
        mount_proposal_routes,
        block,
    )
}

fn proposal_test_with_routes(
    path: &str,
    content: &str,
    options: TestRouteOptions,
    mount: impl FnOnce(RouteParts) -> Router,
    block: impl AsyncFnOnce(Router, &RestHarness, &Path) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    with_temp_tree(
        |root| Ok(write_page(root, path, content)?),
        |root| {
            rest_test(
                root,
                |_| Ok(()),
                options,
                mount,
                async |client, harness| block(client, harness, root).await,
            )
        },
    )
}

async fn get(client: &Router, uri: &str) -> Result<Response, BoxError> {
    Ok(client
        .clone()
        .oneshot(Request::get(uri).body(Body::empty())?)
        .await?)
}

async fn post(
    client: &Router,
    uri: &str,
    media_type: Option<&str>,
    payload: impl Into<Body>,
) -> Result<Response, BoxError> {
    let mut request = Request::post(uri);
    if let Some(media_type) = media_type {
        request = request.header(header::CONTENT_TYPE, media_type);
    }
    Ok(client
        .clone()
        .oneshot(request.body(payload.into())?)
        .await?)
}

async fn propose(client: &Router, payload: impl Into<Body>) -> Result<Response, BoxError> {
    post(client, CHANGES, Some(JSON), payload).await
}

async fn assert_error(
    response: Response,
    expected_status: StatusCode,
    code: &str,
) -> Result<(), BoxError> {
    let status = response.status();
    let envelope = body(response).await?;
    assert_eq!(status, expected_status, "{envelope:?}");
    assert_eq!(envelope["error"]["code"], code, "{envelope:?}");
    Ok(())
}

#[test]
fn the_happy_propose_edit_list_get_reject_round_trip() -> Result<(), BoxError> {
    let old = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/proposal-route/deploy-old.md"
    ));
    let new = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/proposal-route/deploy-new.md"
    ));
    proposal_test("guides/deploy.md", old, async |client, _, _| {
        let (id, hash) = page(&client, "guides/deploy").await?;
        let proposed = propose(&client, propose_edit(&id, &hash, new, None)).await?;
        assert_eq!(proposed.status(), StatusCode::CREATED);
        let proposed = body(proposed).await?;
        let proposal_id = proposed["id"].as_str().expect("proposal ID");
        assert_eq!(proposed["status"], "PENDING");
        assert!(
            proposed["unified_diff"]
                .as_str()
                .expect("unified diff")
                .contains("+New.")
        );

        // The wrapper permits pagination, and the summary exposes base drift and the page ID.
        let list = body(get(&client, CHANGES).await?).await?;
        let [summary] = list["proposals"]
            .as_array()
            .expect("proposals array")
            .as_slice()
        else {
            panic!("expected a single proposal: {list:?}");
        };
        assert_eq!(summary["id"], proposal_id);
        assert!(
            summary
                .as_object()
                .expect("summary object")
                .contains_key("base_drifted")
        );
        assert_eq!(summary["page_id"], id);

        let uri = format!("{CHANGES}/{proposal_id}");
        let detail = body(get(&client, &uri).await?).await?;
        assert!(
            detail["unified_diff"]
                .as_str()
                .expect("unified diff")
                .contains("+New.")
        );
        assert_eq!(primitive_boolean(&detail["base_drifted"]), Some(false));

        let reject = format!("{uri}/reject");
        let rejected = post(&client, &reject, Some(JSON), r#"{"comment":"not now"}"#).await?;
        assert_eq!(rejected.status(), StatusCode::OK);
        let rejected = body(rejected).await?;
        assert_eq!(rejected["status"], "REJECTED");
        assert_eq!(rejected["decision_comment"], "not now");

        assert_error(
            post(&client, &reject, Some(JSON), "{}").await?,
            StatusCode::CONFLICT,
            "not_pending",
        )
        .await?;
        assert_error(
            post(
                &client,
                &format!("{CHANGES}/{UNKNOWN_ID}/reject"),
                Some(JSON),
                "{}",
            )
            .await?,
            StatusCode::NOT_FOUND,
            "not_found",
        )
        .await
    })
}

#[test]
fn the_happy_propose_create_path_stores_a_pending_create_proposal_over_an_empty_base()
-> Result<(), BoxError> {
    let deploy = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/proposal-route/deploy.md"
    ));
    proposal_test("guides/deploy.md", deploy, async |client, _, _| {
        let created = propose(
            &client,
            r##"{"operation":"create","root":"docs","target_path":"guides/new.md","proposed_content":"# New\n\nx\n","rationale":"add a page"}"##,
        ).await?;
        assert_eq!(created.status(), StatusCode::CREATED);
        let created = body(created).await?;
        let diff = created["unified_diff"].as_str().expect("unified diff");
        assert!(
            diff.contains("+# New"),
            "unified_diff missing +# New: {diff:?}"
        );
        Ok(())
    })
}

#[test]
fn proposal_writes_reject_the_wrong_media_type_and_malformed_utf_8_without_persisting()
-> Result<(), BoxError> {
    proposal_test("doc.md", DOC, async |client, _, _| {
        assert_error(
            post(&client, CHANGES, Some("text/plain"), "{}").await?,
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media_type",
        )
        .await?;

        let malformed_utf8 = vec![0x7b, 0x22, 0xff, 0x22, 0x7d];
        assert_error(
            propose(&client, malformed_utf8).await?,
            StatusCode::BAD_REQUEST,
            INVALID_REQUEST,
        )
        .await?;

        let list = body(get(&client, CHANGES).await?).await?;
        assert_eq!(
            list["proposals"].as_array().expect("proposals array").len(),
            0
        );
        Ok(())
    })
}

#[test]
fn decision_routes_reject_non_canonical_proposal_ids_before_invoking_proposal_state_transitions()
-> Result<(), BoxError> {
    proposal_test("doc.md", DOC, async |client, _, _| {
        let uri = format!("{CHANGES}/not-a-uuid");
        assert_error(
            get(&client, &uri).await?,
            StatusCode::BAD_REQUEST,
            INVALID_REQUEST,
        )
        .await?;
        for action in ["approve", "rebase"] {
            assert_error(
                post(&client, &format!("{uri}/{action}"), None, Body::empty()).await?,
                StatusCode::BAD_REQUEST,
                INVALID_REQUEST,
            )
            .await?;
        }
        assert_error(
            post(&client, &format!("{uri}/reject"), Some(JSON), "{}").await?,
            StatusCode::BAD_REQUEST,
            INVALID_REQUEST,
        )
        .await
    })
}

#[test]
fn reject_requires_json_and_rejects_a_malformed_body() -> Result<(), BoxError> {
    proposal_test("doc.md", DOC, async |client, _, _| {
        let uri = format!("{CHANGES}/{UNKNOWN_ID}/reject");
        let wrong_type = post(&client, &uri, Some("text/plain"), "{}").await?;
        assert_eq!(wrong_type.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
        assert_error(
            post(&client, &uri, Some(JSON), "{").await?,
            StatusCode::BAD_REQUEST,
            INVALID_REQUEST,
        )
        .await
    })
}

#[test]
fn decision_routes_expose_the_terminal_state_matrix_and_cap_reject_bodies() -> Result<(), BoxError>
{
    let changed = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/proposal-route/doc-changed.md"
    ));
    let cap = 1_024;
    proposal_test_with_routes(
        "doc.md",
        DOC,
        TestRouteOptions::default(),
        |parts| mount_proposal_routes(parts.with_write_body_cap(cap)),
        async |client, _, _| {
            let (page_id, hash) = page(&client, "doc").await?;
            let proposed =
                body(propose(&client, propose_edit(&page_id, &hash, changed, None)).await?).await?;
            let proposal_id = proposed["id"].as_str().expect("proposal ID");
            let uri = format!("{CHANGES}/{proposal_id}");

            assert_error(
                post(&client, &format!("{uri}/rebase"), None, Body::empty()).await?,
                StatusCode::CONFLICT,
                "not_conflicted",
            )
            .await?;

            let rejected = post(&client, &format!("{uri}/reject"), Some(JSON), "{}").await?;
            assert_eq!(rejected.status(), StatusCode::OK);
            assert_error(
                post(&client, &format!("{uri}/approve"), None, Body::empty()).await?,
                StatusCode::CONFLICT,
                "not_pending",
            )
            .await?;

            let unknown = format!("{CHANGES}/{UNKNOWN_ID}");
            for response in [
                get(&client, &unknown).await?,
                post(&client, &format!("{unknown}/approve"), None, Body::empty()).await?,
                post(&client, &format!("{unknown}/rebase"), None, Body::empty()).await?,
            ] {
                assert_error(response, StatusCode::NOT_FOUND, "not_found").await?;
            }

            let oversize = usize::try_from(cap)? + 1;
            assert_error(
                post(
                    &client,
                    &format!("{unknown}/reject"),
                    Some(JSON),
                    vec![b'x'; oversize],
                )
                .await?,
                StatusCode::PAYLOAD_TOO_LARGE,
                "body_too_large",
            )
            .await
        },
    )
}

#[test]
fn _0_13_i_freeze_proof_the_stored_diff_survives_the_live_page_converging_on_the_proposed_content()
-> Result<(), BoxError> {
    let old = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/proposal-route/doc-old.md"
    ));
    let new = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/proposal-route/doc-converged.md"
    ));
    proposal_test("doc.md", old, async |client, harness, root| {
        let (id, hash) = page(&client, "doc").await?;
        let proposed = body(propose(&client, propose_edit(&id, &hash, new, None)).await?).await?;
        let proposal_id = proposed["id"].as_str().expect("proposal ID");

        // The live page now matches the proposal, so a diff recomputed on read would be empty.
        write_page(root, "doc.md", new)?;
        harness.index.builder.rebuild()?;

        let detail = body(get(&client, &format!("{CHANGES}/{proposal_id}")).await?).await?;
        assert!(
            detail["unified_diff"]
                .as_str()
                .expect("unified diff")
                .contains("+Converged.")
        );
        Ok(())
    })
}

#[test]
fn base_drifted_create_hole_1_false_when_the_target_is_free_true_once_a_file_occupies_it()
-> Result<(), BoxError> {
    let occupied = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/proposal-route/occupied.md"
    ));
    proposal_test("doc.md", DOC, async |client, harness, root| {
        let proposed = propose(
            &client,
            r##"{"operation":"create","root":"docs","target_path":"new.md","proposed_content":"# New\n","rationale":"add"}"##,
        ).await?;
        let proposed = body(proposed).await?;
        let proposal_id = proposed["id"].as_str().expect("proposal ID");
        let uri = format!("{CHANGES}/{proposal_id}");
        assert_eq!(
            primitive_boolean(&body(get(&client, &uri).await?).await?["base_drifted"]),
            Some(false)
        );

        // Target occupancy is a live signal and leaves the stored proposal pending.
        write_page(root, "new.md", occupied)?;
        harness.index.builder.rebuild()?;
        let detail = body(get(&client, &uri).await?).await?;
        assert_eq!(primitive_boolean(&detail["base_drifted"]), Some(true));
        assert_eq!(detail["status"], "PENDING");
        Ok(())
    })
}

#[test]
fn f4_matrix_every_invalid_combination_maps_to_its_pinned_code_status_and_persists_nothing()
-> Result<(), BoxError> {
    let cases = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/proposal-route/invalid-requests.tsv"
    ));
    assert_eq!(cases.lines().count(), 15);
    proposal_test("doc.md", DOC_BODY, async |client, _, _| {
        let (id, hash) = page(&client, "doc").await?;
        let stale = format!("sha256:{}", "0".repeat(64));
        for case in cases.lines() {
            let (name, fields) = case.split_once('\t').expect("case name and fields");
            let (code, payload) = fields.split_once('\t').expect("error code and request");
            let payload = payload
                .replace("$id", &id)
                .replace("$hash", &hash)
                .replace("$stale", &stale);
            let response = propose(&client, payload).await?;
            let status = response.status();
            let response = body(response).await?;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{name}: {response:?}");
            assert_eq!(response["error"]["code"], code, "{name}: {response:?}");
        }

        let list = body(get(&client, CHANGES).await?).await?;
        assert_eq!(
            list["proposals"].as_array().expect("proposals array").len(),
            0
        );
        Ok(())
    })
}

#[test]
fn stale_base_both_branches_a_matching_base_hash_succeeds_an_unproven_deletion_is_503_a_proven_one_is_stale_base()
-> Result<(), BoxError> {
    let edited = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/proposal-route/doc-edited.md"
    ));
    proposal_test("doc.md", DOC_BODY, async |client, harness, root| {
        let (id, hash) = page(&client, "doc").await?;
        let ok = propose(&client, propose_edit(&id, &hash, edited, None)).await?;
        assert_eq!(ok.status(), StatusCode::CREATED);
        let ok = body(ok).await?;
        assert!(
            ok["unified_diff"]
                .as_str()
                .expect("unified diff")
                .contains("+Edited.")
        );

        // The missing bytes leave the live binding in limbo until there is evidence to retire it.
        fs::remove_file(root.join("doc.md"))?;
        harness.index.builder.rebuild()?;
        assert_error(
            propose(&client, propose_edit(&id, &hash, "x", None)).await?,
            StatusCode::SERVICE_UNAVAILABLE,
            "absence_unverified",
        )
        .await?;

        let retirements = &harness.index.retirements;
        let root = RootName::PRIMARY;
        let proof = AbsenceProof::accepted(
            root.clone(),
            AcceptedSource::Operator,
            retirements.observation(&root)?,
            retirements.binding_epoch(&root)?,
            IndexSet::from([BindingRef {
                path: TreePath::require("doc.md")?,
                id: PageId::require(&id)?,
            }]),
        )?;
        // The operator accepts this deletion directly, with no scan witnesses or unavailable root.
        retirements.apply_proofs(&[proof], &HashSet::new(), &HashSet::new, &[])?;
        assert_error(
            propose(&client, propose_edit(&id, &hash, "x", None)).await?,
            StatusCode::BAD_REQUEST,
            "stale_base",
        )
        .await
    })
}

#[test]
fn bom_crlf_in_the_source_survives_verbatim_through_the_proposed_content_blob_diff_well_formed_over_it()
-> Result<(), BoxError> {
    proposal_test("doc.md", DOC, async |client, _, _| {
        // JSON escapes carry the BOM and CRLF through the UTF-8 parser as literal content.
        let created = propose(
            &client,
            r#"{"operation":"create","root":"docs","target_path":"bom.md","proposed_content":"\uFEFF# Title\r\nbody\r\n","rationale":"bom"}"#,
        ).await?;
        assert_eq!(created.status(), StatusCode::CREATED);
        let created = body(created).await?;
        assert!(
            created["unified_diff"]
                .as_str()
                .expect("unified diff")
                .contains("@@ -0,0")
        );
        Ok(())
    })
}

#[test]
fn enforced_read_only_agent_cannot_propose() -> Result<(), BoxError> {
    with_temp_tree(
        |root| Ok(write_page(root, "doc.md", DOC)?),
        |root| {
            rest_test(
                root,
                |_| Ok(()),
                TestRouteOptions {
                    enforced: true,
                    ..TestRouteOptions::default()
                },
                mount_proposal_routes,
                async |client, harness| {
                    let tokens = &harness.index.api_tokens;
                    let token = tokens.mint("reader", AgentMode::ReadOnly, None)?;
                    let bearer = format!("Bearer {}", token.plaintext);
                    let payload = serde_json::json!({
                        "operation": "create",
                        "root": "docs",
                        "target_path": "new.md",
                        "proposed_content": DOC_BODY,
                        "rationale": "add a page"
                    });
                    let response = client
                        .oneshot(
                            Request::post(CHANGES)
                                .header(header::AUTHORIZATION, bearer)
                                .header(header::CONTENT_TYPE, JSON)
                                .body(Body::from(payload.to_string()))?,
                        )
                        .await?;
                    assert_error(response, StatusCode::FORBIDDEN, "forbidden").await
                },
            )
        },
    )
}

#[test]
fn same_origin_proposal_without_host_uses_the_local_authority() -> Result<(), BoxError> {
    proposal_test_with_routes(
        "doc.md",
        DOC,
        TestRouteOptions {
            enforced: true,
            ..TestRouteOptions::default()
        },
        mount_proposal_routes,
        async |client, harness, _| {
            let index = &harness.index;
            let now = SystemClock.now();
            index.user_repository.insert(UserRow {
                id: "fixture-user".into(),
                username: "editor".into(),
                password_hash: "unused by session authentication".into(),
                display_name: None,
                disabled: false,
                created_at: now,
                updated_at: now,
            })?;
            index
                .role_repository
                .upsert("builtin", "fixture-user", Role::Editor, now)?;
            let session = index.session_service.create("fixture-user")?;
            let cookie = format!("{SESSION_COOKIE_NAME}={}", session.plaintext);
            let local = "127.0.0.1:8080".parse()?;
            let payload = r##"{"operation":"create","root":"docs","target_path":"new.md","proposed_content":"# New\n","rationale":"add"}"##;
            let response = client
                .oneshot(
                    Request::post(CHANGES)
                        .extension(LocalAuthority(local))
                        .header(header::ORIGIN, format!("http://{local}"))
                        .header(header::COOKIE, cookie)
                        .header(CSRF_HEADER, URL_SAFE_NO_PAD.encode(session.csrf_token))
                        .header(header::CONTENT_TYPE, JSON)
                        .body(Body::from(payload))?,
                )
                .await?;
            assert_eq!(
                response.status(),
                StatusCode::CREATED,
                "{:?}",
                body(response).await?
            );
            Ok(())
        },
    )
}
