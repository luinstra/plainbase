//! Port of server/src/test/kotlin/com/plainbase/frameworks/ktor/RootPolicyAuthzMatrixTest.kt.
//!
//! Enforced requests exercise two orderings: authentication comes before topology so an
//! anonymous caller learns nothing about a root, and the write gate comes before availability
//! so an ineligible write is not reported as a retryable outage. The editable flag is also
//! exercised with authentication off because it describes the root itself.
//!
//! Browser navigation still needs the shell when a root is down. The SPA reads the tree's
//! availability to show the full-page outage view, while API clients receive the 503.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

use axum::{Router, body::Body, response::Response};
use http::{Method, Request, StatusCode, header};
use plainbase_domain::{
    content::TreePath,
    kt::{Clock, SystemClock},
    page::{IndexedPage, PageId, ProposalId},
    principal::{Agent, Human, Principal},
    repository::{
        AgentMode, AuditRepository, ProposalOperation, ProposalRepository, ProposalRow,
        ProposalStatus, Role, RoleRepository,
    },
    root::{HistoryMode, RootName, UnavailableCause},
    service::CommitGlob,
};

use super::rest_golden::{array, field, primitive_content, request, response_json};
pub use super::root_pin_rest::{error_code, snapshot_page as page};
use super::root_pin_rest::{request_with_body, with_liveness_roots};
use crate::support::liveness::runtime;
use crate::support::rest::{BoxError, fixed_principal};
use crate::support::rest_module::rest_module_client;
use crate::support::rest_multiroot::{
    MultiRootRestHarness, MultiRootRestOptions, finish_rest_fixture, seed_page, test_root,
};

const EDITOR_BODY: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/root-policy-authz-matrix/editor.md"
));
const ASSET: &[u8] = include_bytes!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/root-policy-authz-matrix/asset.bin"
));

/// Use the same three-root fixture for every caller and target combination.
pub fn with_roots<T>(
    principal: Principal,
    role: Option<Role>,
    agent_mode: Option<AgentMode>,
    enforced: bool,
    globs: Vec<CommitGlob>,
    block: impl AsyncFnOnce(Router, &MultiRootRestHarness) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    let main = tempfile::Builder::new().prefix("pb-authz-main").tempdir()?;
    let open = tempfile::Builder::new().prefix("pb-authz-open").tempdir()?;
    let locked = tempfile::Builder::new()
        .prefix("pb-authz-locked")
        .tempdir()?;
    seed_page(main.path(), "guides/deploy.md", "Deploy", "body.")?;
    seed_page(open.path(), "notes/rollback.md", "Rollback", "body.")?;
    seed_page(locked.path(), "notes/frozen.md", "Frozen", "body.")?;
    with_liveness_roots(
        vec![
            test_root("docs", main.path(), true, HistoryMode::Off)?,
            test_root("open", open.path(), true, HistoryMode::Off)?,
            test_root("locked", locked.path(), false, HistoryMode::Off)?,
        ],
        MultiRootRestOptions {
            globs,
            enforced,
            ..MultiRootRestOptions::default()
        },
        |parts, harness| {
            let index = harness.index();
            let resolved = if let Some(mode) = agent_mode {
                let token = index.api_tokens.mint("ci", mode, None)?;
                Principal::Agent(Agent { token_id: token.id })
            } else {
                if let Principal::Human(human) = &principal {
                    index.role_repository.upsert(
                        &human.issuer,
                        &human.external_id,
                        role.ok_or("missing role for the matrix human")?,
                        SystemClock.now(),
                    )?;
                }
                principal
            };
            // A minted agent's identity is only available after the fixture boots.
            Ok(parts.with_extract(fixed_principal(resolved)))
        },
        block,
    )
}

pub async fn edit(client: &Router, id: PageId, hash: &str) -> Result<Response, BoxError> {
    request_with_body(
        client,
        Request::put(format!("/api/v1/pages/{id}"))
            .header(header::CONTENT_TYPE, "text/markdown")
            .header(header::IF_MATCH, format!("\"{hash}\"")),
        EDITOR_BODY,
    )
    .await
}

pub async fn create(client: &Router, root: &str, folder: &str) -> Result<Response, BoxError> {
    request_with_body(
        client,
        Request::post("/api/v1/pages").header(header::CONTENT_TYPE, "application/json"),
        format!(r#"{{"root":"{root}","folder":"{folder}","title":"Fresh"}}"#),
    )
    .await
}

pub async fn asset(client: &Router, id: PageId) -> Result<Response, BoxError> {
    request_with_body(
        client,
        Request::post(format!("/api/v1/pages/{id}/assets?filename=x.png")),
        ASSET,
    )
    .await
}

/// The pending edit a reviewer receives keeps the target's root and original base.
pub fn pending_edit(id: ProposalId, target: &IndexedPage) -> ProposalRow {
    ProposalRow {
        id,
        operation: ProposalOperation::Edit,
        page_id: Some(target.id),
        root: target.root.clone(),
        base_hash: Some(target.content_hash.clone()),
        target_path: target.path.clone(),
        proposed_content: EDITOR_BODY.as_bytes().to_vec(),
        rationale: "raised while the root was still writable".to_owned(),
        diff_artifact: String::new(),
        status: ProposalStatus::Pending,
        author_issuer: "builtin".to_owned(),
        author_external_id: "someone".to_owned(),
        author_label: "someone".to_owned(),
        approver_issuer: None,
        approver_external_id: None,
        decision_comment: None,
        created_at: SystemClock.now(),
        decided_at: None,
        applied_commit: None,
        status_reason: None,
    }
}

pub fn human() -> Principal {
    Principal::Human(Human {
        issuer: "builtin".to_owned(),
        external_id: "someone".to_owned(),
    })
}

async fn assert_error(response: Response, status: StatusCode, code: &str) -> Result<(), BoxError> {
    assert_eq!(response.status(), status);
    assert_eq!(error_code(response).await?, code);
    Ok(())
}

#[test]
fn _1_anonymous_edit_on_a_non_editable_root_is_401_never_root_not_editable_the_bit_must_not_leak_pre_authn()
-> Result<(), BoxError> {
    with_roots(
        Principal::Anonymous,
        None,
        None,
        true,
        vec![],
        async |client, harness| {
            let frozen = page(harness, "locked", "notes/frozen.md")?;
            // A topology refusal would reveal the root's editability before authentication.
            let response = edit(&client, frozen.id, &frozen.content_hash).await?;
            assert_error(response, StatusCode::UNAUTHORIZED, "unauthorized").await
        },
    )
}

#[test]
fn _2_editor_edit_on_a_non_editable_extra_is_403_root_not_editable() -> Result<(), BoxError> {
    with_roots(
        human(),
        Some(Role::Editor),
        None,
        true,
        vec![],
        async |client, harness| {
            let frozen = page(harness, "locked", "notes/frozen.md")?;
            let response = edit(&client, frozen.id, &frozen.content_hash).await?;
            assert_error(response, StatusCode::FORBIDDEN, "root_not_editable").await
        },
    )
}

#[test]
fn _3_editor_edit_on_an_editable_extra_is_200_and_the_bytes_land_in_that_roots_tree()
-> Result<(), BoxError> {
    with_roots(
        human(),
        Some(Role::Editor),
        None,
        true,
        vec![],
        async |client, harness| {
            let rollback = page(harness, "open", "notes/rollback.md")?;
            assert_eq!(
                edit(&client, rollback.id, &rollback.content_hash)
                    .await?
                    .status(),
                StatusCode::OK,
            );
            // A successful reply alone would miss a write routed to the wrong store.
            let bytes = harness
                .store("open")?
                .read(&TreePath::require("notes/rollback.md")?)?
                .ok_or("missing rollback page in open")?;
            assert_eq!(String::from_utf8_lossy(&bytes), EDITOR_BODY);
            Ok(())
        },
    )
}

#[test]
fn _4_viewer_edit_on_an_editable_extra_is_403_forbidden_policy_the_two_403_codes_are_distinguished()
-> Result<(), BoxError> {
    with_roots(
        human(),
        Some(Role::Viewer),
        None,
        true,
        vec![],
        async |client, harness| {
            let rollback = page(harness, "open", "notes/rollback.md")?;
            let response = edit(&client, rollback.id, &rollback.content_hash).await?;
            // Operators need to distinguish a role refusal from an editability refusal.
            assert_error(response, StatusCode::FORBIDDEN, "forbidden").await
        },
    )
}

#[test]
fn _5_editor_create_root_non_editable_is_403_root_not_editable_root_unknown_is_400_invalid_root()
-> Result<(), BoxError> {
    with_roots(
        human(),
        Some(Role::Editor),
        None,
        true,
        vec![],
        async |client, _| {
            let response = create(&client, "locked", "notes").await?;
            assert_error(response, StatusCode::FORBIDDEN, "root_not_editable").await?;
            // A missing root has no editable flag to report.
            let response = create(&client, "nope", "notes").await?;
            assert_error(response, StatusCode::BAD_REQUEST, "invalid_root").await
        },
    )
}

#[test]
fn _6_asset_write_on_a_non_editable_extra_is_403_root_not_editable() -> Result<(), BoxError> {
    with_roots(
        human(),
        Some(Role::Editor),
        None,
        true,
        vec![],
        async |client, harness| {
            let frozen = page(harness, "locked", "notes/frozen.md")?;
            let response = asset(&client, frozen.id).await?;
            assert_error(response, StatusCode::FORBIDDEN, "root_not_editable").await
        },
    )
}

#[test]
fn _7_a_commit_agent_the_primarys_glob_does_not_authorize_an_extra_root_the_same_pattern_under_the_extras_key_does()
-> Result<(), BoxError> {
    // Scoping identical patterns by root prevents a primary-root grant from silently
    // allowing unreviewed writes in other roots with the same layout.
    for (root, status) in [
        (RootName::PRIMARY, StatusCode::ACCEPTED),
        (RootName::require("open")?, StatusCode::OK),
    ] {
        let glob = CommitGlob::parse("notes/**", root.clone())?;
        with_roots(
            Principal::Anonymous,
            None,
            Some(AgentMode::Commit),
            true,
            vec![glob],
            async |client, harness| {
                let rollback = page(harness, "open", "notes/rollback.md")?;
                assert_eq!(
                    edit(&client, rollback.id, &rollback.content_hash)
                        .await?
                        .status(),
                    status,
                    "notes/** declared for {root}",
                );
                Ok(())
            },
        )?;
    }
    Ok(())
}

#[test]
fn _8_propose_edit_against_a_non_editable_root_is_403_root_not_editable_at_propose_time()
-> Result<(), BoxError> {
    with_roots(
        human(),
        Some(Role::Editor),
        None,
        true,
        vec![],
        async |client, harness| {
            let frozen = page(harness, "locked", "notes/frozen.md")?;
            let response = request_with_body(
                &client,
                Request::post("/api/v1/changes").header(header::CONTENT_TYPE, "application/json"),
                format!(
                    concat!(
                        r#"{{"operation":"edit","page_id":"{}","base_hash":"{}","#,
                        r##""proposed_content":"# x\n","rationale":"r"}}"##,
                    ),
                    frozen.id, frozen.content_hash,
                ),
            )
            .await?;
            // Refuse at filing so the review queue cannot accumulate changes nobody can apply.
            assert_error(response, StatusCode::FORBIDDEN, "root_not_editable").await
        },
    )
}

#[test]
fn _10_approve_on_a_root_that_is_both_read_only_and_down_is_403_root_not_editable_never_a_retryable_503()
-> Result<(), BoxError> {
    with_roots(
        human(),
        Some(Role::Admin),
        None,
        true,
        vec![],
        async |client, harness| {
            // Seed the proposal directly to model a write raised before a restart made the root read-only.
            let frozen = page(harness, "locked", "notes/frozen.md")?;
            let id = ProposalId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b61")?;
            harness.proposals().insert(pending_edit(id, &frozen))?;
            harness
                .availability()
                .mark_unavailable(&RootName::require("locked")?, UnavailableCause::Vanished);

            let response = request(
                &client,
                Method::POST,
                &format!("/api/v1/changes/{id}/approve"),
            )
            .await?;
            // The root's policy is known while it is offline. Reporting an outage would invite a futile retry.
            assert_error(response, StatusCode::FORBIDDEN, "root_not_editable").await
        },
    )
}

#[test]
fn _9_anonymous_read_against_an_unavailable_root_is_401_not_503_check_read_precedes_availability()
-> Result<(), BoxError> {
    with_roots(
        Principal::Anonymous,
        None,
        None,
        true,
        vec![],
        async |client, harness| {
            let rollback = page(harness, "open", "notes/rollback.md")?;
            harness
                .availability()
                .mark_unavailable(&RootName::require("open")?, UnavailableCause::Vanished);

            let by_id = format!("/api/v1/pages/{}", rollback.id);
            let by_path = "/api/v1/pages/by-path/open/notes/rollback";
            for path in [by_id.as_str(), by_path] {
                let response = request(&client, Method::GET, path).await?;
                assert_error(response, StatusCode::UNAUTHORIZED, "unauthorized").await?;
            }
            // Markdown negotiation must preserve the refusal so anonymous callers cannot infer disk availability.
            for path in [by_id.as_str(), by_path, "/open/notes/rollback"] {
                let response = request_with_body(
                    &client,
                    Request::get(path).header(header::ACCEPT, "text/markdown"),
                    Body::empty(),
                )
                .await?;
                assert_error(response, StatusCode::UNAUTHORIZED, "unauthorized").await?;
            }
            let browse = request(&client, Method::GET, "/browse/open/notes/rollback.md").await?;
            assert_eq!(browse.status(), StatusCode::UNAUTHORIZED);
            Ok(())
        },
    )
}

#[test]
fn _11_anonymous_unavailable_root_still_serves_the_shell_never_a_503() -> Result<(), BoxError> {
    with_roots(
        Principal::Anonymous,
        None,
        None,
        true,
        vec![],
        async |client, harness| {
            harness
                .availability()
                .mark_unavailable(&RootName::require("open")?, UnavailableCause::Vanished);
            // The public shell must stay reachable without disclosing availability.
            let shell = request(&client, Method::GET, "/open/notes/rollback").await?;
            assert_eq!(shell.status(), StatusCode::OK);
            Ok(())
        },
    )
}

#[test]
fn _11b_an_authenticated_reader_gets_the_html_shell_by_default_while_markdown_gets_structured_503()
-> Result<(), BoxError> {
    with_roots(
        human(),
        Some(Role::Viewer),
        None,
        true,
        vec![],
        async |client, harness| {
            harness
                .availability()
                .mark_unavailable(&RootName::require("open")?, UnavailableCause::Vanished);

            let canonical = "/open/notes/rollback";
            let by_path = "/api/v1/pages/by-path/open/notes/rollback";
            // A cold browser load needs the shell so the SPA can show the outage from the tree.
            let shell = request(&client, Method::GET, canonical).await?;
            assert_eq!(shell.status(), StatusCode::OK);
            assert!(
                shell
                    .headers()
                    .get(header::CONTENT_TYPE)
                    .is_some_and(|value| {
                        String::from_utf8_lossy(value.as_bytes()).contains("text/html")
                    })
            );
            assert_eq!(
                request(&client, Method::GET, by_path).await?.status(),
                StatusCode::SERVICE_UNAVAILABLE
            );

            for path in [by_path, canonical] {
                let markdown = request_with_body(
                    &client,
                    Request::get(path).header(header::ACCEPT, "text/markdown"),
                    Body::empty(),
                )
                .await?;
                let retry_after = markdown.headers().get(header::RETRY_AFTER).cloned();
                assert_error(
                    markdown,
                    StatusCode::SERVICE_UNAVAILABLE,
                    "root_unavailable",
                )
                .await?;
                assert_eq!(
                    retry_after.as_ref().map(|value| value.as_bytes()),
                    Some(b"300".as_slice())
                );
            }
            Ok(())
        },
    )
}

#[test]
fn _11c_the_same_under_auth_mode_off_what_ci_boots_the_shell_at_the_landing_url_and_one_level_deeper_alike()
-> Result<(), BoxError> {
    with_roots(
        Principal::Anonymous,
        None,
        None,
        false,
        vec![],
        async |client, harness| {
            harness
                .availability()
                .mark_unavailable(&RootName::require("open")?, UnavailableCause::Vanished);
            // With auth off, Anonymous can reach the availability arm on both shell URLs.
            for path in ["/open/notes/rollback", "/open"] {
                assert_eq!(
                    request(&client, Method::GET, path).await?.status(),
                    StatusCode::OK
                );
            }
            let api = request(
                &client,
                Method::GET,
                "/api/v1/pages/by-path/open/notes/rollback",
            )
            .await?;
            assert_eq!(api.status(), StatusCode::SERVICE_UNAVAILABLE);
            Ok(())
        },
    )
}

#[test]
fn _12_anonymous_edit_of_an_unknown_page_id_is_401_never_404_the_write_surface_is_not_an_existence_oracle()
-> Result<(), BoxError> {
    with_roots(
        Principal::Anonymous,
        None,
        None,
        true,
        vec![],
        async |client, _| {
            let unknown = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5f")?;
            // Different statuses for known and unknown IDs would expose page existence.
            let response = edit(&client, unknown, &format!("sha256:{}", "0".repeat(64))).await?;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            Ok(())
        },
    )
}

#[test]
fn _13_14_16_17_the_boot_arm_anonymous_401_viewer_read_503_editor_edit_503_never_404_never_a_leak()
-> Result<(), BoxError> {
    fn boot(
        main: &Path,
        missing: &Path,
        orphan: PageId,
        principal: Principal,
        role: Option<Role>,
        block: impl AsyncFnOnce(Router) -> Result<(), BoxError>,
    ) -> Result<(), BoxError> {
        let mut harness = MultiRootRestHarness::new(vec![
            test_root("docs", main, true, HistoryMode::Off)?,
            test_root("away", missing, true, HistoryMode::Off)?,
        ])?;
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // Only the persisted binding knows about the page in the never-scanned root.
            harness.id_map_only("away", "notes/orphan.md", orphan)?;
            let parts = harness.boot(MultiRootRestOptions {
                enforced: true,
                ..MultiRootRestOptions::default()
            })?;
            if let Principal::Human(human) = &principal {
                harness.index().role_repository.upsert(
                    &human.issuer,
                    &human.external_id,
                    role.ok_or("missing role for the boot fixture human")?,
                    SystemClock.now(),
                )?;
            }
            let client = rest_module_client(parts.with_extract(fixed_principal(principal)))?;
            runtime().block_on(block(client))
        }));
        // Join request work before closing the stores on every exit.
        finish_rest_fixture(outcome, [harness.close()])
    }

    let main = tempfile::Builder::new()
        .prefix("pb-authz-boot-main")
        .tempdir()?;
    let gone = tempfile::Builder::new()
        .prefix("pb-authz-boot-gone")
        .tempdir()?;
    seed_page(main.path(), "guides/deploy.md", "Deploy", "body.")?;
    let missing = gone.path().join("never-there");
    let orphan = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b60")?;
    let url = format!("/api/v1/pages/{orphan}");
    let zero_hash = format!("sha256:{}", "0".repeat(64));

    boot(
        main.path(),
        &missing,
        orphan,
        Principal::Anonymous,
        None,
        async |client| {
            // Anonymous callers must learn neither existence nor root availability.
            assert_eq!(
                request(&client, Method::GET, &url).await?.status(),
                StatusCode::UNAUTHORIZED
            );
            assert_eq!(
                edit(&client, orphan, &zero_hash).await?.status(),
                StatusCode::UNAUTHORIZED
            );
            Ok(())
        },
    )?;
    boot(
        main.path(),
        &missing,
        orphan,
        human(),
        Some(Role::Viewer),
        async |client| {
            let response = request(&client, Method::GET, &url).await?;
            assert_error(
                response,
                StatusCode::SERVICE_UNAVAILABLE,
                "root_unavailable",
            )
            .await
        },
    )?;
    boot(
        main.path(),
        &missing,
        orphan,
        human(),
        Some(Role::Editor),
        async |client| {
            // An authorized writer must receive the same retryable refusal as a reader.
            let response = edit(&client, orphan, &zero_hash).await?;
            assert_error(
                response,
                StatusCode::SERVICE_UNAVAILABLE,
                "root_unavailable",
            )
            .await
        },
    )
}

#[test]
fn _10_15_a_denied_write_audits_the_rooted_resource_an_unrooted_target_keeps_the_bare_id_no_golden_churn()
-> Result<(), BoxError> {
    with_roots(
        human(),
        Some(Role::Viewer),
        None,
        true,
        vec![],
        async |client, harness| {
            let rollback = page(harness, "open", "notes/rollback.md")?;
            let response = edit(&client, rollback.id, &rollback.content_hash).await?;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);

            let unknown = PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b61")?;
            let response = edit(&client, unknown, &format!("sha256:{}", "0".repeat(64))).await?;
            assert_eq!(response.status(), StatusCode::FORBIDDEN);

            let rows = harness.audit().recent(50)?;
            // An auditor needs the owning tree when one is known. An unknown ID has no owner to record.
            for resource in [format!("open:{}", rollback.id), unknown.to_string()] {
                let decisions: Vec<_> = rows
                    .iter()
                    .filter(|row| row.action == "EDIT" && row.resource == resource)
                    .map(|row| row.decision.as_str())
                    .collect();
                assert_eq!(decisions, ["denied"], "{resource}");
            }
            Ok(())
        },
    )
}

#[test]
fn the_write_gate_precedes_availability_a_non_editable_and_unavailable_root_answers_403_not_503()
-> Result<(), BoxError> {
    with_roots(
        human(),
        Some(Role::Editor),
        None,
        true,
        vec![],
        async |client, harness| {
            let frozen = page(harness, "locked", "notes/frozen.md")?;
            harness
                .availability()
                .mark_unavailable(&RootName::require("locked")?, UnavailableCause::Vanished);
            // Reporting an outage for a write that can never succeed invites futile retries.
            let response = edit(&client, frozen.id, &frozen.content_hash).await?;
            assert_error(response, StatusCode::FORBIDDEN, "root_not_editable").await
        },
    )
}

#[test]
fn editable_is_topology_not_authorization_it_denies_even_under_auth_mode_off()
-> Result<(), BoxError> {
    with_roots(
        Principal::Anonymous,
        None,
        None,
        false,
        vec![],
        async |client, harness| {
            let frozen = page(harness, "locked", "notes/frozen.md")?;
            // Loopback dev and CI still need the configured read-only boundary with auth off.
            let response = edit(&client, frozen.id, &frozen.content_hash).await?;
            assert_error(response, StatusCode::FORBIDDEN, "root_not_editable").await
        },
    )
}

#[test]
fn and_it_is_on_the_wire_per_root_without_it_the_spa_offers_edit_new_on_a_root_whose_every_write_403s()
-> Result<(), BoxError> {
    with_roots(
        Principal::Anonymous,
        None,
        None,
        false,
        vec![],
        async |client, _| {
            // The tree lets the SPA hide Edit/New before a user types into an editor that cannot save.
            let body = response_json(request(&client, Method::GET, "/api/v1/tree").await?).await?;
            let mut editable_by_root = BTreeMap::new();
            for entry in array(field(&body, "roots")?)? {
                editable_by_root.insert(
                    primitive_content(field(entry, "root")?)?,
                    primitive_content(field(entry, "editable")?)?,
                );
            }
            assert_eq!(
                editable_by_root,
                BTreeMap::from([
                    ("docs".to_owned(), "true".to_owned()),
                    ("open".to_owned(), "true".to_owned()),
                    ("locked".to_owned(), "false".to_owned()),
                ])
            );
            Ok(())
        },
    )
}
