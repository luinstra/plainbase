//! Port of `server/src/test/kotlin/com/plainbase/frameworks/mcp/McpServerEnforcedTest.kt`.
//! Exercise the production mount with an enforced fixture so token and root policy are active.

pub mod support;

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::{Router, extract::Request};
use http::StatusCode;
use http_body_util::BodyExt;
use plainbase_domain::principal::Principal;
use plainbase_http::mcp::{build_plainbase_mcp_server, mcp_routes, mcp_routes_with};
use plainbase_http::{PrincipalExtraction, PrincipalExtractionInput, decide_principal_extraction};
use serde_json::{Value, json};
use tower::ServiceExt;

use support::mcp::{McpHarness, McpHarnessOptions, McpResponse, mcp_router_test, mcp_test};
use support::mcp_result::{is_err, text};
use support::rest::BoxError;

const UNAUTHORIZED_BODY: &str =
    r#"{"error":{"code":"unauthorized","message":"Authentication required"}}"#;
const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

pub fn propose_args(page_id: &str, base_hash: &str) -> Value {
    json!({
        "operation": "edit",
        "page_id": page_id,
        "base_hash": base_hash,
        "proposed_content": include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/mcp/edited-doc.md")),
        "rationale": "improve the doc",
    })
}

fn unknown_bearer() -> String {
    format!("pb_0123456789abcdef_{}", "a".repeat(43))
}

fn enforced_mcp_test(
    options: McpHarnessOptions,
    test: impl AsyncFnOnce(&McpHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    mcp_test(
        options,
        |parts, token| Ok(mcp_routes(parts.seal(), token)?),
        test,
    )
}

async fn request_through_router(
    router: &Router,
    mut request: Request,
) -> Result<McpResponse, BoxError> {
    request.extensions_mut().insert(LOOPBACK);
    tokio::time::timeout(Duration::from_secs(5), async {
        let (parts, body) = router.clone().oneshot(request).await?.into_parts();
        let body = String::from_utf8(body.collect().await?.to_bytes().to_vec())?;
        Ok(McpResponse {
            status: parts.status,
            headers: parts.headers,
            body,
        })
    })
    .await?
}

fn record_token_stamps(harness: &McpHarness) -> Result<(), BoxError> {
    // Observe each persisted write, even when two stamps would share the same millisecond.
    harness.index.app_db.autocommit(|db| {
        db.execute_batch(
            "CREATE TABLE mcp_token_stamps (token_id TEXT NOT NULL);
             CREATE TRIGGER record_mcp_token_stamp AFTER UPDATE OF last_used_at ON api_tokens
             BEGIN
                 INSERT INTO mcp_token_stamps VALUES (NEW.id);
             END;",
        )?;
        Ok(())
    })
}

fn token_stamps(harness: &McpHarness) -> Result<i64, BoxError> {
    harness.index.app_db.autocommit(|db| {
        Ok(
            db.query_row("SELECT count(*) FROM mcp_token_stamps", [], |row| {
                row.get(0)
            })?,
        )
    })
}

#[test]
fn no_bearer_the_sse_get_is_401_before_the_stream_opens() -> Result<(), BoxError> {
    enforced_mcp_test(McpHarnessOptions::default(), async |harness| {
        let response = harness.raw_mcp_get(None, None).await?;
        assert_eq!(response.status, StatusCode::UNAUTHORIZED);
        Ok(())
    })
}

#[test]
fn a_pb_shaped_but_unknown_bearer_401_resolves_to_anonymous_upstream_non_agent()
-> Result<(), BoxError> {
    enforced_mcp_test(McpHarnessOptions::default(), async |harness| {
        let response = harness.raw_mcp_get(Some(&unknown_bearer()), None).await?;
        assert_eq!(response.status, StatusCode::UNAUTHORIZED);
        Ok(())
    })
}

#[test]
fn insecure_transport_the_agent_only_extraction_refuses_before_the_secret_is_touched_the_gate_maps_it_to_421()
-> Result<(), BoxError> {
    // The loopback listener is always secure. Exercise the mount's agent-only extraction with a remote peer.
    let extraction = decide_principal_extraction(
        PrincipalExtractionInput {
            bearer: Some(&unknown_bearer()),
            cookie: None,
            remote_host: "8.8.8.8",
            forwarded_proto_values: &[],
            trusted_proxy_cidrs: &[],
            builtin_auth_enabled: false,
            proxy_auth_enabled: false,
            proxy_identity_values: &[],
            presented_proxy_secrets: &[],
            configured_proxy_secret: None,
        },
        |_| Ok(Principal::Anonymous),
        |_| Ok(None),
    )?;
    assert_eq!(extraction, PrincipalExtraction::InsecureTransportRefused);
    Ok(())
}

#[test]
fn read_only_agent_the_read_tools_succeed_but_propose_change_is_forbidden() -> Result<(), BoxError>
{
    enforced_mcp_test(McpHarnessOptions::default(), async |harness| {
        let bearer = &harness.read_only_bearer;
        let page_id = harness.seed_page_id.to_string();
        let page_args = json!({"id": page_id});
        for (tool, args) in [
            ("search", json!({"q": "Doc"})),
            ("read_page", page_args.clone()),
            ("get_page_metadata", page_args.clone()),
            ("validate_links", page_args),
            ("list_changes", json!({})),
        ] {
            let result = harness.call(bearer, tool, args).await?;
            assert!(!is_err(&result), "{tool}: {result}");
        }
        let denied = harness
            .call(
                bearer,
                "propose_change",
                propose_args(&page_id, &harness.seed_base_hash),
            )
            .await?;
        assert!(is_err(&denied), "{denied}");
        assert!(text(&denied).contains("forbidden"), "{denied}");
        Ok(())
    })
}

#[test]
fn propose_agent_propose_change_succeeds_a_pending_proposal_and_the_reads_succeed_too()
-> Result<(), BoxError> {
    enforced_mcp_test(McpHarnessOptions::default(), async |harness| {
        check_propose_agent(harness, async |name, args| {
            harness.call(&harness.propose_bearer, name, args).await
        })
        .await
    })
}

#[test]
fn propose_agent_propose_change_succeeds_a_pending_proposal_and_the_reads_succeed_too_in_process()
-> Result<(), BoxError> {
    mcp_router_test(
        McpHarnessOptions::default(),
        |parts, token| Ok(mcp_routes(parts.seal(), token)?),
        async |router, harness| {
            check_propose_agent(harness, async |name, args| {
                let request = harness.tool_request(&harness.propose_bearer, name, args)?;
                request_through_router(&router, request)
                    .await?
                    .rpc_result(1)
            })
            .await
        },
    )
}

async fn check_propose_agent(
    harness: &McpHarness,
    mut call: impl AsyncFnMut(&str, Value) -> Result<Value, BoxError>,
) -> Result<(), BoxError> {
    let page_id = harness.seed_page_id.to_string();
    let read = call("read_page", json!({"id": page_id})).await?;
    assert!(!is_err(&read), "{read}");
    let created = call(
        "propose_change",
        propose_args(&page_id, &harness.seed_base_hash),
    )
    .await?;
    assert!(!is_err(&created), "{created}");
    assert!(text(&created).contains("PENDING"), "{created}");
    Ok(())
}

#[test]
fn a_read_only_root_denies_propose_change_with_the_shared_root_not_editable_code_one_vocabulary_across_surfaces()
-> Result<(), BoxError> {
    enforced_mcp_test(
        McpHarnessOptions {
            editable: false,
            ..McpHarnessOptions::default()
        },
        async |harness| {
            let bearer = &harness.propose_bearer;
            let page_id = harness.seed_page_id.to_string();
            let read = harness
                .call(bearer, "read_page", json!({"id": page_id}))
                .await?;
            assert!(
                !is_err(&read),
                "root editability must leave reads available: {read}"
            );
            let denied = harness
                .call(
                    bearer,
                    "propose_change",
                    propose_args(&page_id, &harness.seed_base_hash),
                )
                .await?;
            assert!(is_err(&denied), "{denied}");
            // A shared topology code tells the agent that retrying with another token would still fail.
            assert!(text(&denied).contains("root_not_editable"), "{denied}");
            Ok(())
        },
    )
}

fn with_revoked_propose_token(
    test: impl AsyncFnOnce(&McpHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let tool_server_built = Arc::new(AtomicBool::new(false));
    let observed = tool_server_built.clone();
    mcp_test(
        McpHarnessOptions::default(),
        |parts, token| {
            Ok(mcp_routes_with(parts.seal(), token, move |state| {
                observed.store(true, Ordering::SeqCst);
                build_plainbase_mcp_server(state)
            })?)
        },
        async |harness| {
            let before = harness
                .call(&harness.propose_bearer, "list_changes", json!({}))
                .await?;
            assert!(!is_err(&before), "{before}");
            // Each accepted stateless tool request builds a handler after authentication.
            assert!(tool_server_built.swap(false, Ordering::SeqCst));
            harness.revoke_propose_token()?;
            test(harness).await?;
            assert!(
                !tool_server_built.load(Ordering::SeqCst),
                "revoked request reached rmcp"
            );
            Ok(())
        },
    )
}

#[test]
fn existence_non_leak_via_revocation_a_known_and_an_unknown_read_both_return_the_identical_forbidden_error()
-> Result<(), BoxError> {
    with_revoked_propose_token(async |harness| {
        let bearer = &harness.propose_bearer;
        let known = harness
            .call_response(
                bearer,
                "read_page",
                json!({"id": harness.seed_page_id.to_string()}),
            )
            .await?;
        let unknown = harness
            .call_response(
                bearer,
                "read_page",
                json!({"id": "00000000-0000-7000-8000-000000000000"}),
            )
            .await?;
        assert_eq!(known.status, StatusCode::UNAUTHORIZED);
        assert_eq!(unknown.status, StatusCode::UNAUTHORIZED);
        // Authentication runs before page lookup, so the two refusal bodies also match.
        assert_eq!(known.body, unknown.body);
        assert_eq!(known.body, UNAUTHORIZED_BODY);
        Ok(())
    })
}

#[test]
fn revocation_mid_session_the_next_propose_change_is_denied_the_facade_re_reads_mode_of_live()
-> Result<(), BoxError> {
    with_revoked_propose_token(async |harness| {
        let args = propose_args(&harness.seed_page_id.to_string(), &harness.seed_base_hash);
        let denied = harness
            .call_response(&harness.propose_bearer, "propose_change", args)
            .await?;
        assert_eq!(denied.status, StatusCode::UNAUTHORIZED);
        assert_eq!(denied.body, UNAUTHORIZED_BODY);
        Ok(())
    })
}

mod rust_only {
    use plainbase_http::mcp::mcp_routes;

    use super::support;
    use super::support::mcp::{McpHarnessOptions, mcp_router_test};
    use super::support::rest::BoxError;
    use super::{
        LOOPBACK, UNAUTHORIZED_BODY, is_err, propose_args, record_token_stamps,
        request_through_router, text, token_stamps,
    };

    #[test]
    fn revoked_bearer_does_not_persist_a_proposal() -> Result<(), BoxError> {
        mcp_router_test(
            McpHarnessOptions::default(),
            |parts, token| Ok(mcp_routes(parts.seal(), token)?),
            async |router, harness| {
                harness.revoke_propose_token()?;
                let args = propose_args(&harness.seed_page_id.to_string(), &harness.seed_base_hash);
                let request =
                    harness.tool_request(&harness.propose_bearer, "propose_change", args)?;
                let denied = request_through_router(&router, request).await?;
                assert_eq!(denied.status, http::StatusCode::UNAUTHORIZED);
                assert!(harness.proposal_rows()?.is_empty());
                Ok(())
            },
        )
    }

    mod authority {
        use std::net::{IpAddr, Ipv4Addr};

        use axum::{Router, body::Body, response::Response};
        use http::{HeaderValue, Request, StatusCode, header};
        use http_body_util::BodyExt;
        use plainbase_http::mcp::mcp_routes;
        use tower::ServiceExt;

        use super::support::mcp::{McpHarness, McpHarnessOptions, mcp_router_test};
        use super::support::rest::BoxError;
        use super::{LOOPBACK, record_token_stamps, token_stamps};

        const REMOTE: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
        const AUTHORITY_CASES: &str = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/mcp/authority.tsv"
        ));

        struct AuthorityCase {
            name: &'static str,
            target: &'static str,
            host: &'static str,
            origin: &'static str,
            status: StatusCode,
            content_type: &'static str,
            stamps: i64,
            body: &'static str,
        }

        fn authority_cases(group: &str, expected: usize) -> Result<Vec<AuthorityCase>, BoxError> {
            let rows: Vec<_> = AUTHORITY_CASES
                .lines()
                .filter(|line| !line.starts_with('#'))
                .collect();
            assert_eq!(rows.len(), 20, "authority fixture size");
            let mut cases = Vec::new();
            for row in rows {
                let columns: Vec<_> = row.split('\t').collect();
                let [
                    row_group,
                    name,
                    target,
                    host,
                    origin,
                    status,
                    stamps,
                    content_type,
                    body,
                ] = columns.as_slice()
                else {
                    return Err(format!("Invalid authority fixture row {row}").into());
                };
                if *row_group == group {
                    cases.push(AuthorityCase {
                        name,
                        target,
                        host,
                        origin,
                        status: status.parse()?,
                        content_type,
                        stamps: stamps.parse()?,
                        body,
                    });
                }
            }
            assert_eq!(cases.len(), expected, "{group}");
            Ok(cases)
        }

        impl AuthorityCase {
            async fn get(
                &self,
                router: &Router,
                bearer: &str,
                peer: IpAddr,
            ) -> Result<Response, BoxError> {
                let mut request = Request::get(self.target)
                    .header(header::ACCEPT, "text/event-stream")
                    .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
                    .extension(peer);
                if self.host != "-" {
                    let value = if let Some(prefix) = self.host.strip_suffix("\\xff") {
                        let mut raw = prefix.as_bytes().to_vec();
                        raw.push(0xff);
                        HeaderValue::from_bytes(&raw)?
                    } else {
                        HeaderValue::from_bytes(self.host.as_bytes())?
                    };
                    request = request.header(header::HOST, value);
                }
                if self.origin != "-" {
                    request = request.header(header::ORIGIN, self.origin);
                }
                Ok(router.clone().oneshot(request.body(Body::empty())?).await?)
            }

            async fn check(
                &self,
                router: &Router,
                harness: &McpHarness,
                peer: IpAddr,
            ) -> Result<(), BoxError> {
                let before = token_stamps(harness)?;
                let (parts, body) = self
                    .get(router, &harness.propose_bearer, peer)
                    .await?
                    .into_parts();
                let bytes = body.collect().await?.to_bytes();
                assert_eq!(parts.status, self.status, "{}", self.name);
                assert_eq!(
                    parts.headers[header::CONTENT_TYPE],
                    self.content_type,
                    "{}",
                    self.name
                );
                assert_eq!(bytes.as_ref(), self.body.as_bytes(), "{}", self.name);
                assert_eq!(
                    token_stamps(harness)?,
                    before + self.stamps,
                    "{}",
                    self.name
                );
                Ok(())
            }
        }

        fn authority_test(
            test: impl AsyncFnOnce(Router, &McpHarness) -> Result<(), BoxError>,
        ) -> Result<(), BoxError> {
            mcp_router_test(
                McpHarnessOptions::default(),
                |parts, token| Ok(mcp_routes(parts.seal(), token)?),
                async move |router, harness| {
                    record_token_stamps(harness)?;
                    test(router, harness).await
                },
            )
        }

        fn replay(group: &str, expected: usize) -> Result<(), BoxError> {
            let cases = authority_cases(group, expected)?;
            authority_test(async move |router, harness| {
                for case in cases {
                    case.check(&router, harness, LOOPBACK).await?;
                }
                Ok(())
            })
        }

        #[test]
        fn allowed_host_admits_with_or_without_a_port() -> Result<(), BoxError> {
            replay("host-port", 2)
        }

        #[test]
        fn allowed_host_is_case_insensitive() -> Result<(), BoxError> {
            replay("host-case", 1)
        }

        #[test]
        fn unlisted_ipv6_host_is_refused_with_or_without_a_port() -> Result<(), BoxError> {
            replay("host-ipv6", 2)
        }

        #[test]
        fn malformed_and_non_utf8_hosts_are_refused() -> Result<(), BoxError> {
            replay("host-malformed", 2)
        }

        #[test]
        fn missing_host_requires_an_allowed_uri_authority() -> Result<(), BoxError> {
            replay("host-absent", 2)
        }

        #[test]
        fn disallowed_host_is_refused_before_origin_is_checked() -> Result<(), BoxError> {
            replay("host-disallowed", 2)
        }

        #[test]
        fn missing_origin_is_allowed() -> Result<(), BoxError> {
            replay("origin-absent", 1)
        }

        #[test]
        fn null_origin_is_refused_as_unparseable() -> Result<(), BoxError> {
            replay("origin-null", 1)
        }

        #[test]
        fn allowed_origin_admits_with_default_port_explicit_port_or_trailing_slash()
        -> Result<(), BoxError> {
            replay("origin-port", 3)
        }

        #[test]
        fn disallowed_origin_is_refused_before_authentication() -> Result<(), BoxError> {
            replay("origin-disallowed", 1)
        }

        #[test]
        fn rmcp_rejects_host_syntax_after_the_outer_check_and_one_stamp() -> Result<(), BoxError> {
            replay("rmcp-host", 1)
        }

        #[test]
        fn insecure_transport_answers_421_before_credential_lookup() -> Result<(), BoxError> {
            let cases = authority_cases("insecure", 2)?;
            let [allowed, _] = cases.as_slice() else {
                return Err("Expected the two insecure authority cases".into());
            };
            authority_test(async |router, harness| {
                let bearer = &harness.propose_bearer;
                let response = allowed.get(&router, bearer, LOOPBACK).await?;
                assert_eq!(response.status(), StatusCode::NOT_FOUND);
                assert_eq!(token_stamps(harness)?, 1);

                // A lookup of this token now fails when the repository decodes the stored mode.
                harness.index.app_db.autocommit::<_, BoxError>(|db| {
                    let changed = db.execute(
                        "UPDATE api_tokens SET mode = 'read_only' WHERE id = ?1",
                        [&harness.propose_token_id],
                    )?;
                    assert_eq!(changed, 1);
                    Ok(())
                })?;
                for case in &cases {
                    case.check(&router, harness, REMOTE).await?;
                }
                let response = allowed.get(&router, bearer, LOOPBACK).await?;
                assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
                assert_eq!(token_stamps(harness)?, 1);
                Ok(())
            })
        }
    }

    mod method_gate {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        use axum::body::Body;
        use http::{Method, Request, StatusCode, header};
        use plainbase_domain::kt::{Clock, SystemClock};
        use plainbase_domain::repository::{UserRepository, UserRow};
        use plainbase_http::SESSION_COOKIE_NAME;
        use plainbase_http::mcp::{MCP_PATH, build_plainbase_mcp_server, mcp_routes_with};

        use super::support::mcp::{McpHarness, McpHarnessOptions, mcp_router_test};
        use super::support::rest::BoxError;
        use super::{record_token_stamps, request_through_router, token_stamps};

        const CASES: &str = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/mcp/method-gate.tsv"
        ));
        const TOOL_CALL: &str = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/mcp/method-gate-call.json"
        ));

        fn human_cookie(harness: &McpHarness) -> Result<String, BoxError> {
            let now = SystemClock.now();
            let user_id = "fixture-user";
            harness.index.user_repository.insert(UserRow {
                id: user_id.into(),
                username: "editor".into(),
                password_hash: "unused by session authentication".into(),
                display_name: None,
                disabled: false,
                created_at: now,
                updated_at: now,
            })?;
            let cookie = harness.index.session_service.create(user_id)?.plaintext;
            let authenticated = harness.index.session_service.authenticate(&cookie)?;
            assert_eq!(
                authenticated.map(|session| session.principal.external_id),
                Some(user_id.to_owned())
            );
            Ok(format!("{SESSION_COOKIE_NAME}={cookie}"))
        }

        fn replay(case: &str) -> Result<(), BoxError> {
            let rows: Vec<_> = CASES
                .lines()
                .filter(|line| !line.starts_with('#'))
                .collect();
            assert_eq!(rows.len(), 12, "method gate fixture size");
            let row = rows
                .iter()
                .find(|row| row.split_once('\t').is_some_and(|(name, _)| name == case))
                .ok_or_else(|| format!("Missing method gate case {case}"))?;
            let columns: Vec<_> = row.split('\t').collect();
            let [
                _,
                methods,
                credential,
                accept,
                version,
                status,
                stamps,
                allow,
                content_type,
                body,
            ] = columns.as_slice()
            else {
                return Err(format!("Invalid method gate fixture row {row}").into());
            };
            let status: StatusCode = status.parse()?;
            let stamps: i64 = stamps.parse()?;
            let tool_server_built = Arc::new(AtomicBool::new(false));
            let observed = tool_server_built.clone();
            mcp_router_test(
                McpHarnessOptions::default(),
                |parts, token| {
                    Ok(mcp_routes_with(parts.seal(), token, move |state| {
                        observed.store(true, Ordering::SeqCst);
                        build_plainbase_mcp_server(state)
                    })?)
                },
                async |router, harness| {
                    record_token_stamps(harness)?;
                    let authorization = match *credential {
                        "active" => Some(format!("Bearer {}", harness.propose_bearer)),
                        "revoked" => {
                            harness.revoke_propose_token()?;
                            Some(format!("Bearer {}", harness.propose_bearer))
                        }
                        "none" | "human" => None,
                        _ => return Err(format!("Invalid credential for {case}").into()),
                    };
                    let cookie = (*credential == "human")
                        .then(|| human_cookie(harness))
                        .transpose()?;
                    for method in methods.split(',') {
                        let mut request = Request::builder()
                            .method(method)
                            .uri(MCP_PATH)
                            .header(header::HOST, "127.0.0.1");
                        if let Some(value) = &authorization {
                            request = request.header(header::AUTHORIZATION, value);
                        }
                        if let Some(value) = &cookie {
                            request = request.header(header::COOKIE, value);
                        }
                        if *accept != "-" {
                            request = request.header(header::ACCEPT, *accept);
                        }
                        if *version != "-" {
                            request = request.header("mcp-protocol-version", *version);
                        }
                        let request = if method == Method::POST {
                            request
                                .header(header::CONTENT_TYPE, "application/json")
                                .body(Body::from(TOOL_CALL))?
                        } else {
                            request.body(Body::empty())?
                        };
                        let before = token_stamps(harness)?;
                        let response = request_through_router(&router, request).await?;
                        assert_eq!(response.status, status, "{case} {method}");
                        assert_eq!(response.body, *body, "{case} {method}");
                        assert_eq!(
                            response
                                .headers
                                .get(header::ALLOW)
                                .map(|v| v.to_str())
                                .transpose()?,
                            (*allow != "-").then_some(*allow),
                            "{case} {method}"
                        );
                        assert_eq!(
                            response
                                .headers
                                .get(header::CONTENT_TYPE)
                                .map(|v| v.to_str())
                                .transpose()?,
                            (*content_type != "-").then_some(*content_type),
                            "{case} {method}"
                        );
                        assert_eq!(token_stamps(harness)?, before + stamps, "{case} {method}");
                        assert!(
                            !tool_server_built.load(Ordering::SeqCst),
                            "{case} {method} constructed a tool handler"
                        );
                    }
                    Ok(())
                },
            )
        }

        #[test]
        fn delete_with_revoked_bearer_is_unauthorized() -> Result<(), BoxError> {
            replay("delete-revoked")
        }

        #[test]
        fn delete_with_valid_bearer_is_method_not_allowed_after_one_stamp() -> Result<(), BoxError>
        {
            replay("delete-allowed-valid")
        }

        #[test]
        fn put_with_valid_bearer_is_method_not_allowed() -> Result<(), BoxError> {
            replay("put-allowed-valid")
        }

        #[test]
        fn patch_with_valid_bearer_is_method_not_allowed() -> Result<(), BoxError> {
            replay("patch-allowed-valid")
        }

        #[test]
        fn headerless_event_stream_get_points_to_streamable_http() -> Result<(), BoxError> {
            replay("get-legacy-sse")
        }

        #[test]
        fn event_stream_get_at_2025_06_18_is_method_not_allowed() -> Result<(), BoxError> {
            replay("get-protocol-2025-06-18")
        }

        #[test]
        fn event_stream_get_at_2025_11_25_is_method_not_allowed() -> Result<(), BoxError> {
            replay("get-protocol-2025-11-25")
        }

        #[test]
        fn event_stream_get_at_2026_07_28_is_method_not_allowed() -> Result<(), BoxError> {
            replay("get-protocol-2026-07-28")
        }

        #[test]
        fn get_without_event_stream_accept_is_method_not_allowed() -> Result<(), BoxError> {
            replay("get-no-event-accept")
        }

        #[test]
        fn get_and_post_without_bearer_are_unauthorized() -> Result<(), BoxError> {
            replay("no-bearer")
        }

        #[test]
        fn get_and_post_with_a_human_session_are_unauthorized() -> Result<(), BoxError> {
            replay("non-agent")
        }

        #[test]
        fn get_and_post_with_a_revoked_bearer_are_unauthorized() -> Result<(), BoxError> {
            replay("revoked")
        }
    }

    mod stateless_headers {
        use axum::Router;
        use axum::body::Body;
        use http::{HeaderValue, Request, StatusCode, header};
        use plainbase_config::PlainbaseConfig;
        use plainbase_http::mcp::{
            MCP_PATH, PlainbaseMcpServer, build_plainbase_mcp_server, mcp_routes, mcp_routes_with,
        };
        use rmcp::ServerHandler;
        use rmcp::model::{
            ErrorData, InitializeRequestParams, InitializeResult, ProtocolVersion, ServerConfig,
        };
        use rmcp::service::{RequestContext, RoleServer};

        use super::support::mcp::{McpHarness, McpHarnessOptions, mcp_router_test};
        use super::support::rest::BoxError;
        use super::{record_token_stamps, request_through_router, token_stamps};

        const CASES: &str = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/mcp/stateless-headers.tsv"
        ));

        fn replay(case: &str) -> Result<(), BoxError> {
            replay_all(&[case])
        }

        fn replay_all(cases: &[&str]) -> Result<(), BoxError> {
            mcp_router_test(
                McpHarnessOptions::default(),
                |parts, token| Ok(mcp_routes(parts.seal(), token)?),
                async |router, harness| {
                    record_token_stamps(harness)?;
                    for case in cases {
                        assert_case(&router, harness, case).await?;
                    }
                    Ok(())
                },
            )
        }

        async fn assert_case(
            router: &Router,
            harness: &McpHarness,
            case: &str,
        ) -> Result<(), BoxError> {
            let rows: Vec<_> = CASES
                .lines()
                .filter(|line| !line.starts_with('#'))
                .collect();
            assert_eq!(rows.len(), 26, "stateless fixture size");
            let row = rows
                .iter()
                .find(|row| row.split_once('\t').is_some_and(|(name, _)| name == case))
                .ok_or_else(|| format!("Missing stateless header fixture row {case}"))?;
            let columns: Vec<_> = row.split('\t').collect();
            let [
                _,
                version,
                method,
                request_body,
                status,
                content_type,
                response_body,
            ] = columns.as_slice()
            else {
                return Err(format!("Invalid stateless header fixture row {case}").into());
            };
            let status: StatusCode = status.parse()?;
            let version = match *version {
                "-" => None,
                r"\xff" => Some(HeaderValue::from_bytes(&[0xff])?),
                value => Some(HeaderValue::from_static(value)),
            };

            let mut request = Request::post(MCP_PATH)
                .header(header::HOST, "127.0.0.1")
                .header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", harness.propose_bearer),
                )
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header(header::CONTENT_TYPE, "application/json");
            if let Some(version) = version {
                request = request.header("mcp-protocol-version", version);
            }
            if *method != "-" {
                request = request.header("mcp-method", *method);
            }
            let before = token_stamps(harness)?;
            let response =
                request_through_router(router, request.body(Body::from(*request_body))?).await?;
            assert_eq!(response.status, status, "{case}: {}", response.body);
            assert_eq!(
                response
                    .headers
                    .get(header::CONTENT_TYPE)
                    .map(HeaderValue::to_str)
                    .transpose()?,
                (*content_type != "-").then_some(*content_type),
                "{case}"
            );
            assert!(!response.headers.contains_key("mcp-session-id"), "{case}");
            if *content_type == "text/event-stream" {
                let data = response_body.replace("<server-version>", PlainbaseConfig::VERSION);
                assert_eq!(response.body, format!("{data}\n\n"), "{case}");
            } else if *response_body == "-" {
                assert!(response.body.is_empty(), "{case}: {}", response.body);
            } else {
                assert_eq!(response.body, *response_body, "{case}");
            }
            assert_eq!(token_stamps(harness)?, before + 1, "{case}");
            Ok(())
        }

        #[test]
        fn initialize_without_a_version_header_is_served() -> Result<(), BoxError> {
            replay("initialize")
        }

        #[test]
        fn initialize_with_a_mismatched_version_header_returns_invalid_request()
        -> Result<(), BoxError> {
            replay("a-init-mismatch")
        }

        #[test]
        fn initialize_with_a_non_utf8_version_header_returns_invalid_request()
        -> Result<(), BoxError> {
            replay("a-init-nonutf8")
        }

        #[test]
        fn initialize_with_a_matching_unknown_version_is_served_with_the_fallback()
        -> Result<(), BoxError> {
            replay("a-init-matching-unknown")
        }

        #[test]
        fn modern_initialize_with_a_contradictory_method_header_returns_header_mismatch()
        -> Result<(), BoxError> {
            replay("c-init-method-mismatch")
        }

        #[test]
        fn request_with_a_non_utf8_version_header_returns_plain_text() -> Result<(), BoxError> {
            replay("b-request-nonutf8")
        }

        #[test]
        fn request_with_an_unknown_version_header_without_meta_returns_plain_text()
        -> Result<(), BoxError> {
            replay("b-request-unknown")
        }

        #[test]
        fn request_with_an_unknown_version_header_and_matching_meta_reaches_negotiation()
        -> Result<(), BoxError> {
            replay("b-request-unknown-with-meta")
        }

        #[test]
        fn notification_with_an_unknown_version_header_and_matching_meta_returns_plain_text()
        -> Result<(), BoxError> {
            replay("b-notification-unknown-with-meta")
        }

        #[test]
        fn modern_request_with_meta_and_without_a_method_header_is_refused() -> Result<(), BoxError>
        {
            replay("c-request-missing-method")
        }

        #[test]
        fn modern_tool_call_without_a_name_header_is_refused() -> Result<(), BoxError> {
            replay("c-tools-call-missing-name")
        }

        #[test]
        fn modern_prompt_get_without_a_name_header_is_refused() -> Result<(), BoxError> {
            replay("c-prompts-get-missing-name")
        }

        #[test]
        fn missing_method_takes_precedence_over_missing_name_and_meta() -> Result<(), BoxError> {
            replay("c-combined-missing-headers-and-meta")
        }

        #[test]
        fn legacy_version_without_a_method_header_serves_ping() -> Result<(), BoxError> {
            replay("c-legacy-header-no-method")
        }

        #[test]
        fn modern_request_with_a_method_header_and_without_meta_is_invalid() -> Result<(), BoxError>
        {
            replay("d-modern-missing-meta")
        }

        #[test]
        fn headerless_discovery_without_meta_is_invalid() -> Result<(), BoxError> {
            // An empty params object keeps discovery typed, isolating its own metadata requirement.
            replay("d-discover-missing-meta")
        }

        #[test]
        fn request_meta_requires_a_version_header() -> Result<(), BoxError> {
            replay("d-meta-missing-header")
        }

        #[test]
        fn request_meta_requires_a_matching_version_header() -> Result<(), BoxError> {
            replay("d-meta-header-mismatch")
        }

        #[test]
        fn request_without_meta_serves_its_rpc_error_over_http_200() -> Result<(), BoxError> {
            replay("e-error-http-200")
        }

        #[test]
        fn headerless_initialize_uses_the_body_version_and_returns_the_negotiated_fallback()
        -> Result<(), BoxError> {
            struct InitializeObserver(PlainbaseMcpServer);

            impl ServerHandler for InitializeObserver {
                fn get_info(&self) -> ServerConfig {
                    self.0.get_info()
                }

                async fn initialize(
                    &self,
                    request: InitializeRequestParams,
                    context: RequestContext<RoleServer>,
                ) -> Result<InitializeResult, ErrorData> {
                    // Negotiation rewrites the reply version, so observe the request context first.
                    let version = context.protocol_version();
                    if version.as_ref() != Some(&ProtocolVersion::V_2026_07_28) {
                        return Err(ErrorData::internal_error(
                            format!("Unexpected initialize context version: {version:?}"),
                            None,
                        ));
                    }
                    self.0.initialize(request, context).await
                }
            }

            mcp_router_test(
                McpHarnessOptions::default(),
                |parts, token| {
                    Ok(mcp_routes_with(parts.seal(), token, |state| {
                        InitializeObserver(build_plainbase_mcp_server(state))
                    })?)
                },
                async |router, harness| {
                    record_token_stamps(harness)?;
                    assert_case(&router, harness, "e-init-current-headerless").await
                },
            )
        }

        #[test]
        fn tools_list_negotiates_successfully_with_request_metadata() -> Result<(), BoxError> {
            replay("f-tools-list")
        }

        #[test]
        fn unknown_method_with_request_metadata_returns_http_404() -> Result<(), BoxError> {
            replay("f-unknown-method")
        }

        #[test]
        fn discovery_without_client_capabilities_returns_invalid_params() -> Result<(), BoxError> {
            replay("f-discover-missing-capabilities")
        }

        #[test]
        fn authenticated_discovery_is_followed_by_a_separately_authenticated_tools_list()
        -> Result<(), BoxError> {
            replay_all(&["f-discover-valid", "f-tools-list"])
        }

        #[test]
        fn notification_returns_an_empty_http_202() -> Result<(), BoxError> {
            replay("g-notification")
        }

        #[test]
        fn a_json_rpc_response_is_rejected_without_echoing_its_id() -> Result<(), BoxError> {
            replay("h-response")
        }
    }

    mod post_body_and_stamps {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        use axum::{Router, body::Body};
        use http::{HeaderName, HeaderValue, Request, StatusCode, header, request::Builder};
        use plainbase_http::mcp::{
            MCP_PATH, build_plainbase_mcp_server, mcp_routes, mcp_routes_with,
        };
        use serde_json::json;

        use super::support::mcp::{McpHarness, McpHarnessOptions, McpResponse, mcp_router_test};
        use super::support::mcp_result::is_err;
        use super::support::rest::BoxError;
        use super::{UNAUTHORIZED_BODY, record_token_stamps, request_through_router, token_stamps};

        const POST_BODIES: &str = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/mcp/post-bodies.tsv"
        ));
        const TOOLS_LIST: &str = r#"{"jsonrpc":"2.0","method":"tools/list","id":1}"#;
        const SESSION_HEADER: &str = "mcp-session-id";

        fn post(target: &str, bearer: &str) -> Builder {
            Request::post(target)
                .header(header::HOST, "127.0.0.1")
                .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
                .header(header::ACCEPT, "application/json, text/event-stream")
                .header(header::CONTENT_TYPE, "application/json")
        }

        fn with_token_stamps(
            test: impl AsyncFnOnce(Router, &McpHarness) -> Result<(), BoxError>,
        ) -> Result<(), BoxError> {
            mcp_router_test(
                McpHarnessOptions::default(),
                |parts, token| Ok(mcp_routes(parts.seal(), token)?),
                async move |router, harness| {
                    record_token_stamps(harness)?;
                    test(router, harness).await
                },
            )
        }

        fn replay_body(case: &str) -> Result<(), BoxError> {
            let rows: Vec<_> = POST_BODIES
                .lines()
                .filter(|line| !line.starts_with('#'))
                .collect();
            assert_eq!(rows.len(), 6, "POST body fixture size");
            let row = rows
                .iter()
                .find(|row| row.split_once('\t').is_some_and(|(name, _)| name == case))
                .ok_or_else(|| format!("Missing POST body fixture row {case}"))?;
            let columns: Vec<_> = row.split('\t').collect();
            let [_, input, status, content_type, output] = columns.as_slice() else {
                return Err(format!("Invalid POST body fixture row {case}").into());
            };
            let status: StatusCode = status.parse()?;
            let output: String = serde_json::from_str(output)?;
            with_token_stamps(async move |router, harness| {
                let request = post(MCP_PATH, &harness.propose_bearer).body(Body::from(*input))?;
                let response = request_through_router(&router, request).await?;
                assert_eq!(response.status, status, "{case}: {}", response.body);
                assert_eq!(
                    response
                        .headers
                        .get(header::CONTENT_TYPE)
                        .map(HeaderValue::to_str)
                        .transpose()?,
                    (*content_type != "-").then_some(*content_type),
                    "{case}"
                );
                assert_eq!(response.body, output, "{case}");
                assert!(!response.headers.contains_key(SESSION_HEADER), "{case}");
                assert_eq!(token_stamps(harness)?, 1, "{case}");
                Ok(())
            })
        }

        #[test]
        fn malformed_json_returns_the_kotlin_parse_refusal() -> Result<(), BoxError> {
            replay_body("malformed-json")
        }

        #[test]
        fn a_json_rpc_batch_returns_the_kotlin_array_refusal() -> Result<(), BoxError> {
            replay_body("batch")
        }

        #[test]
        fn the_captured_request_with_129_nested_arrays_is_refused() -> Result<(), BoxError> {
            replay_body("nesting-129")
        }

        async fn post_with_nested_unused_field(
            router: &Router,
            harness: &McpHarness,
            containers: usize,
        ) -> Result<McpResponse, BoxError> {
            // The envelope and params object account for two containers.
            let arrays = containers - 2;
            let body = format!(
                r#"{{"jsonrpc":"2.0","method":"tools/list","id":1,"params":{{"extra":{}0{}}}}}"#,
                "[".repeat(arrays),
                "]".repeat(arrays),
            );
            let request = post(MCP_PATH, &harness.propose_bearer).body(Body::from(body))?;
            request_through_router(router, request).await
        }

        #[test]
        fn nesting_at_127_containers_in_an_unused_field_is_accepted() -> Result<(), BoxError> {
            with_token_stamps(async |router, harness| {
                let response = post_with_nested_unused_field(&router, harness, 127).await?;
                assert_eq!(
                    response.rpc_result(1)?["tools"].as_array().map(Vec::len),
                    Some(11)
                );
                assert_eq!(token_stamps(harness)?, 1);
                Ok(())
            })
        }

        #[test]
        fn nesting_at_128_containers_in_an_unused_field_is_refused() -> Result<(), BoxError> {
            with_token_stamps(async |router, harness| {
                let response = post_with_nested_unused_field(&router, harness, 128).await?;
                assert_eq!(response.status, StatusCode::BAD_REQUEST);
                assert_eq!(
                    response.body,
                    "Invalid message: JSON nesting exceeds 127 containers"
                );
                assert_eq!(token_stamps(harness)?, 1);
                Ok(())
            })
        }

        #[test]
        fn an_empty_object_returns_rmcps_typed_parse_refusal() -> Result<(), BoxError> {
            replay_body("empty-object")
        }

        #[test]
        fn null_arguments_reach_the_tool_as_absent() -> Result<(), BoxError> {
            replay_body("arguments-null")
        }

        #[test]
        fn array_arguments_return_invalid_params_with_the_request_id() -> Result<(), BoxError> {
            replay_body("arguments-array")
        }

        #[test]
        fn each_authenticated_post_stamps_once() -> Result<(), BoxError> {
            with_token_stamps(async |router, harness| {
                for expected in 1..=3 {
                    let request =
                        post(MCP_PATH, &harness.propose_bearer).body(Body::from(TOOLS_LIST))?;
                    let response = request_through_router(&router, request).await?;
                    let result = response.rpc_result(1)?;
                    assert_eq!(result["tools"].as_array().map(Vec::len), Some(11));
                    assert_eq!(token_stamps(harness)?, expected);
                }
                Ok(())
            })
        }

        #[test]
        fn a_revoked_bearer_returns_401_before_any_tool_or_stamp() -> Result<(), BoxError> {
            let tool_server_built = Arc::new(AtomicBool::new(false));
            let observed = tool_server_built.clone();
            mcp_router_test(
                McpHarnessOptions::default(),
                |parts, token| {
                    Ok(mcp_routes_with(parts.seal(), token, move |state| {
                        observed.store(true, Ordering::SeqCst);
                        build_plainbase_mcp_server(state)
                    })?)
                },
                async |router, harness| {
                    record_token_stamps(harness)?;
                    let request =
                        || harness.tool_request(&harness.propose_bearer, "list_changes", json!({}));
                    let result = request_through_router(&router, request()?)
                        .await?
                        .rpc_result(1)?;
                    assert!(!is_err(&result), "{result}");
                    assert!(tool_server_built.swap(false, Ordering::SeqCst));
                    assert_eq!(token_stamps(harness)?, 1);

                    harness.revoke_propose_token()?;
                    let denied = request_through_router(&router, request()?).await?;
                    assert_eq!(denied.status, StatusCode::UNAUTHORIZED);
                    assert_eq!(denied.body, UNAUTHORIZED_BODY);
                    assert_eq!(token_stamps(harness)?, 1);
                    assert!(!tool_server_built.load(Ordering::SeqCst));
                    Ok(())
                },
            )
        }

        #[test]
        fn a_post_refused_by_rmcp_still_stamps_once() -> Result<(), BoxError> {
            with_token_stamps(async |router, harness| {
                let request = post(MCP_PATH, &harness.propose_bearer)
                    .header("mcp-protocol-version", "2099-01-01")
                    .body(Body::from(TOOLS_LIST))?;
                let response = request_through_router(&router, request).await?;
                assert_eq!(response.status, StatusCode::BAD_REQUEST);
                assert_eq!(
                    response.body,
                    "Bad Request: Unsupported MCP-Protocol-Version: 2099-01-01"
                );
                assert_eq!(token_stamps(harness)?, 1);
                Ok(())
            })
        }

        fn check_authority_does_not_stamp(
            header: HeaderName,
            value: &'static str,
            message: &str,
        ) -> Result<(), BoxError> {
            with_token_stamps(async |router, harness| {
                let request =
                    || post(MCP_PATH, &harness.propose_bearer).body(Body::from(TOOLS_LIST));
                let mut denied = request()?;
                denied
                    .headers_mut()
                    .insert(header, HeaderValue::from_static(value));
                let denied = request_through_router(&router, denied).await?;
                assert_eq!(denied.status, StatusCode::FORBIDDEN);
                assert_eq!(
                    denied.body,
                    json!({"error": {"code": -32000, "message": message}, "jsonrpc": "2.0"})
                        .to_string()
                );
                assert_eq!(token_stamps(harness)?, 0);

                let allowed = request_through_router(&router, request()?).await?;
                assert_eq!(allowed.status, StatusCode::OK);
                assert_eq!(token_stamps(harness)?, 1);
                Ok(())
            })
        }

        #[test]
        fn a_disallowed_host_does_not_stamp_the_bearer() -> Result<(), BoxError> {
            check_authority_does_not_stamp(
                header::HOST,
                "outside.invalid",
                "Invalid Host: outside.invalid",
            )
        }

        #[test]
        fn a_disallowed_origin_does_not_stamp_the_bearer() -> Result<(), BoxError> {
            check_authority_does_not_stamp(
                header::ORIGIN,
                "https://outside.invalid",
                "Invalid Origin host: outside.invalid",
            )
        }

        #[test]
        fn a_session_id_header_or_query_is_ignored() -> Result<(), BoxError> {
            with_token_stamps(async |router, harness| {
                let bearer = &harness.propose_bearer;
                let request = post(MCP_PATH, bearer).body(Body::from(TOOLS_LIST))?;
                let baseline = request_through_router(&router, request).await?;
                let result = baseline.rpc_result(1)?;
                assert_eq!(result["tools"].as_array().map(Vec::len), Some(11));
                assert_eq!(baseline.headers[header::CONTENT_TYPE], "text/event-stream");
                assert!(!baseline.headers.contains_key(SESSION_HEADER));
                assert_eq!(token_stamps(harness)?, 1);

                let target = format!("{MCP_PATH}?sessionId=ignored");
                for (request, stamps) in [
                    (post(MCP_PATH, bearer).header(SESSION_HEADER, "ignored"), 2),
                    (post(&target, bearer), 3),
                ] {
                    let response =
                        request_through_router(&router, request.body(Body::from(TOOLS_LIST))?)
                            .await?;
                    assert_eq!(response.status, baseline.status);
                    assert_eq!(
                        response.headers[header::CONTENT_TYPE],
                        baseline.headers[header::CONTENT_TYPE]
                    );
                    assert_eq!(response.body, baseline.body);
                    assert!(!response.headers.contains_key(SESSION_HEADER));
                    assert_eq!(token_stamps(harness)?, stamps);
                }
                Ok(())
            })
        }
    }

    mod request_ownership {
        use std::error::Error;
        use std::io;
        use std::net::Ipv4Addr;
        use std::pin::Pin;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex, OnceLock, mpsc};
        use std::task::{Context, Poll};
        use std::time::Duration;

        use axum::{Router, body::Body, extract::Request};
        use http::{StatusCode, header};
        use http_body_util::BodyExt;
        use plainbase_domain::content::TreePath;
        use plainbase_domain::page::ProposalId;
        use plainbase_domain::repository::{
            ProposalRepository, ProposalRow, ProposalStatus, ProposalSummaryRow, StoreError,
        };
        use plainbase_http::HttpAdmission;
        use plainbase_http::mcp::{
            PlainbaseMcpServer, build_plainbase_mcp_server, mcp_routes, mcp_routes_with,
        };
        use rmcp::ServerHandler;
        use rmcp::model::{CallToolRequestParams, CallToolResponse, ErrorData, ServerConfig};
        use rmcp::service::{RequestContext, RoleServer};
        use serde_json::{Value, json};
        use time::OffsetDateTime;
        use tokio::io::{
            AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf,
        };
        use tokio::net::{TcpListener, TcpStream};
        use tokio::sync::{Barrier, Notify, oneshot};
        use tokio::task::JoinSet;
        use tokio::time::{sleep, timeout};
        use tokio_util::sync::CancellationToken;
        use tracing::instrument::WithSubscriber;

        use super::support::mcp::{
            McpHarness, McpHarnessOptions, mcp_connection_test, mcp_http1_request, mcp_router_test,
            serve_mcp_connection,
        };
        use super::support::rest::BoxError;
        use super::{
            LOOPBACK, is_err, propose_args, record_token_stamps, request_through_router, text,
            token_stamps,
        };

        const DEADLINE: Duration = Duration::from_secs(5);
        const CASES: &str = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/mcp/argument-tree.tsv"
        ));
        const EDITED_DOC: &str = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/mcp/edited-doc.md"
        ));

        #[derive(Clone, Copy)]
        enum DispatchPath {
            Headerless,
            PerRequest,
        }

        impl DispatchPath {
            fn tool_post(
                self,
                harness: &McpHarness,
                bearer: &str,
                tool: &str,
                raw: &str,
            ) -> Result<Request, http::Error> {
                match self {
                    Self::Headerless => {
                        harness.rpc_request(Some(bearer), Body::from(raw.to_owned()))
                    }
                    Self::PerRequest => {
                        let body = raw.replacen(
                        r#""params":{"#,
                        r#""params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientInfo":{"name":"mcp-mount-test","version":"1"},"io.modelcontextprotocol/clientCapabilities":{}},"#,
                        1,
                    );
                        let mut request = harness.rpc_request(Some(bearer), Body::from(body))?;
                        let headers = request.headers_mut();
                        headers.insert("mcp-protocol-version", "2026-07-28".parse()?);
                        headers.insert("mcp-method", "tools/call".parse()?);
                        headers.insert("mcp-name", tool.parse()?);
                        Ok(request)
                    }
                }
            }
        }

        fn fixture(name: &str) -> &'static str {
            assert_eq!(CASES.lines().count(), 4, "argument tree fixture size");
            CASES
                .lines()
                .filter_map(|line| line.split_once('\t'))
                .find_map(|(case, raw)| (case == name).then_some(raw))
                .expect("argument tree fixture case")
        }

        fn with_mounted_router(
            test: impl AsyncFnOnce(Router, &McpHarness) -> Result<(), BoxError>,
        ) -> Result<(), BoxError> {
            mcp_router_test(
                McpHarnessOptions::default(),
                |parts, token| Ok(mcp_routes(parts.seal(), token)?),
                test,
            )
        }

        fn assert_invalid_id(result: &Value, spelling: &str) -> Result<(), BoxError> {
            assert!(is_err(result), "{result}");
            assert_eq!(
                serde_json::from_str::<Value>(text(result))?,
                json!({"error": {
                    "code": "invalid_page_id",
                    "message": format!("Not a canonical-shape UUID: '{spelling}'"),
                }}),
            );
            Ok(())
        }

        fn check_read_page_argument(case: &str, spelling: &str) -> Result<(), BoxError> {
            with_mounted_router(async |router, harness| {
                record_token_stamps(harness)?;
                for (path, stamps) in [(DispatchPath::Headerless, 1), (DispatchPath::PerRequest, 2)]
                {
                    let request = path.tool_post(
                        harness,
                        &harness.propose_bearer,
                        "read_page",
                        fixture(case),
                    )?;
                    let response = request_through_router(&router, request).await?;
                    assert_eq!(response.headers[header::CONTENT_TYPE], "text/event-stream");
                    assert_invalid_id(&response.rpc_result(1)?, spelling)?;
                    assert_eq!(token_stamps(harness)?, stamps);
                }
                Ok(())
            })
        }

        #[test]
        fn raw_exponent_spelling_reaches_the_tool_on_both_paths() -> Result<(), BoxError> {
            check_read_page_argument("numeric", "1e2")
        }

        #[test]
        fn a_lone_surrogate_reaches_create_proposal_validation_on_both_paths()
        -> Result<(), BoxError> {
            // Each request gets its own fixture because both target the same create path.
            for path in [DispatchPath::Headerless, DispatchPath::PerRequest] {
                with_mounted_router(async |router, harness| {
                    record_token_stamps(harness)?;
                    let request = path.tool_post(
                        harness,
                        &harness.propose_bearer,
                        "propose_change",
                        fixture("surrogate"),
                    )?;
                    let response = request_through_router(&router, request).await?;
                    assert_eq!(response.headers[header::CONTENT_TYPE], "text/event-stream");
                    let result = response.rpc_result(1)?;
                    assert!(!is_err(&result), "{result}");
                    let proposed: Value = serde_json::from_str(text(&result))?;
                    let rows = harness.proposal_rows()?;
                    assert_eq!(rows.len(), 1);
                    let row = &rows[0];
                    let page_id = row
                        .page_id
                        .ok_or("create proposal did not reserve a page id")?;
                    assert_eq!(proposed["id"], row.id.value().to_string());
                    assert_eq!(proposed["status"], "PENDING");
                    assert_eq!(row.status, ProposalStatus::Pending);
                    assert_eq!(row.target_path.value(), "new.md");
                    assert_eq!(
                        proposed["unified_diff"],
                        format!(
                            "@@ -0,0 +1,4 @@\n+---\n+id: {page_id}\n+---\n+?\n\\ No newline at end of file\n"
                        ),
                    );
                    assert_eq!(
                        harness.proposal_content_bytes()?,
                        format!("---\nid: {page_id}\n---\n?").as_bytes()
                    );
                    assert_eq!(token_stamps(harness)?, 1);
                    Ok(())
                })?;
            }
            Ok(())
        }

        #[test]
        fn an_unquoted_argument_key_reaches_the_tool_on_both_paths() -> Result<(), BoxError> {
            check_read_page_argument("unquoted", "bad")
        }

        #[test]
        fn the_four_mib_body_cap_admits_the_boundary_and_refuses_an_oversize_post()
        -> Result<(), BoxError> {
            const CAP: usize = 4 * 1024 * 1024;
            let constructed = Arc::new(AtomicBool::new(false));
            let observed = constructed.clone();
            mcp_router_test(
                McpHarnessOptions::default(),
                |parts, token| {
                    Ok(mcp_routes_with(parts.seal(), token, move |state| {
                        observed.store(true, Ordering::SeqCst);
                        build_plainbase_mcp_server(state)
                    })?)
                },
                async |router, harness| {
                    record_token_stamps(harness)?;
                    let template = fixture("over-cap");
                    let body = template.replace("{padding}", &"x".repeat(CAP));
                    let request =
                        harness.rpc_request(Some(&harness.propose_bearer), Body::from(body))?;
                    let response = request_through_router(&router, request).await?;
                    assert_eq!(response.status, StatusCode::PAYLOAD_TOO_LARGE);
                    assert_eq!(
                        response.headers[header::CONTENT_TYPE],
                        "text/plain; charset=UTF-8"
                    );
                    assert_eq!(
                        response.body,
                        "Request body exceeds the maximum of 4194304 bytes."
                    );
                    assert_eq!(token_stamps(harness)?, 1);
                    assert!(!constructed.load(Ordering::SeqCst));

                    let overhead = template.len() - "{padding}".len();
                    let at_cap = template.replace("{padding}", &"x".repeat(CAP - overhead));
                    assert_eq!(at_cap.len(), CAP);
                    let request =
                        harness.rpc_request(Some(&harness.propose_bearer), Body::from(at_cap))?;
                    let response = request_through_router(&router, request).await?;
                    assert_invalid_id(&response.rpc_result(1)?, "x")?;
                    assert_eq!(token_stamps(harness)?, 2);
                    assert!(constructed.load(Ordering::SeqCst));
                    Ok(())
                },
            )
        }

        #[test]
        fn the_four_mib_body_cap_admits_a_post_with_a_bare_argument_key() -> Result<(), BoxError> {
            const CAP: usize = 4 * 1024 * 1024;
            const PREFIX: &str = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"read_page","arguments":{id:"x","padding":""#;
            const SUFFIX: &str = r#""}}}"#;
            with_mounted_router(async |router, harness| {
                let raw = format!(
                    "{PREFIX}{}{SUFFIX}",
                    "x".repeat(CAP - PREFIX.len() - SUFFIX.len())
                );
                assert_eq!(raw.len(), CAP);
                let request =
                    harness.rpc_request(Some(&harness.propose_bearer), Body::from(raw))?;
                let response = request_through_router(&router, request).await?;
                assert_invalid_id(&response.rpc_result(1)?, "x")
            })
        }

        #[derive(Clone)]
        enum ToolObservation {
            Concurrent(Arc<Barrier>),
            Held(Arc<OnceLock<CancellationToken>>),
        }

        struct ObservingTool(PlainbaseMcpServer, ToolObservation);

        impl ServerHandler for ObservingTool {
            fn get_info(&self) -> ServerConfig {
                self.0.get_info()
            }

            async fn call_tool(
                &self,
                request: CallToolRequestParams,
                context: RequestContext<RoleServer>,
            ) -> Result<CallToolResponse, ErrorData> {
                match &self.1 {
                    ToolObservation::Concurrent(barrier) => {
                        barrier.wait().await;
                    }
                    ToolObservation::Held(token) => {
                        assert!(token.set(context.ct.clone()).is_ok(), "one held tool call");
                    }
                }
                self.0.call_tool(request, context).await
            }
        }

        fn spawn_connection(
            connections: &mut JoinSet<Result<(), hyper::Error>>,
            router: Router,
            stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
        ) {
            connections
                .spawn(serve_mcp_connection(router, LOOPBACK, stream).with_current_subscriber());
        }

        #[test]
        fn concurrent_clients_reusing_an_id_get_their_own_argument_tree() -> Result<(), BoxError> {
            let barrier = ToolObservation::Concurrent(Arc::new(Barrier::new(2)));
            mcp_connection_test(
                McpHarnessOptions::default(),
                |parts, token| {
                    Ok(mcp_routes_with(parts.seal(), token, move |state| {
                        ObservingTool(build_plainbase_mcp_server(state), barrier.clone())
                    })?)
                },
                async |router, harness, admission, _| {
                    record_token_stamps(harness)?;
                    let first = DispatchPath::Headerless.tool_post(
                        harness,
                        &harness.read_only_bearer,
                        "read_page",
                        fixture("numeric"),
                    )?;
                    let second = DispatchPath::PerRequest.tool_post(
                        harness,
                        &harness.propose_bearer,
                        "read_page",
                        &fixture("numeric").replace("1e2", "2e2"),
                    )?;
                    let mut connections = JoinSet::new();
                    let (client_one, server_one) = tokio::io::duplex(4096);
                    let (client_two, server_two) = tokio::io::duplex(4096);
                    spawn_connection(&mut connections, router.clone(), server_one);
                    spawn_connection(&mut connections, router, server_two);
                    timeout(DEADLINE, async {
                        let (first, second) = tokio::try_join!(
                            mcp_http1_request(client_one, first),
                            mcp_http1_request(client_two, second),
                        )?;
                        assert_invalid_id(&first.rpc_result(1)?, "1e2")?;
                        assert_invalid_id(&second.rpc_result(1)?, "2e2")?;
                        assert_eq!(token_stamps(harness)?, 2);
                        while let Some(connection) = connections.join_next().await {
                            connection??;
                        }
                        assert_eq!(admission.admitted_count(), 0);
                        Ok::<(), BoxError>(())
                    })
                    .await?
                },
            )
        }

        struct HeldInsert {
            delegate: Arc<dyn ProposalRepository>,
            entered: Arc<Notify>,
            release: Mutex<mpsc::Receiver<()>>,
        }

        macro_rules! forward_proposals {
        ($($name:ident($($arg:ident: $ty:ty),*) -> $output:ty;)*) => {
            $(fn $name(&self, $($arg: $ty),*) -> Result<$output, StoreError> {
                self.delegate.$name($($arg),*)
            })*
        };
    }

        impl ProposalRepository for HeldInsert {
            fn insert(&self, row: ProposalRow) -> Result<(), StoreError> {
                // Park the real tool's blocking hop just before the durable insert, outside its write transaction.
                self.entered.notify_one();
                self.release
                    .lock()
                    .map_err(|_| StoreError::new("held proposal release lock poisoned"))?
                    .recv_timeout(DEADLINE)
                    .map_err(|error| {
                        StoreError::caused_by("held proposal was not released", error)
                    })?;
                self.delegate.insert(row)
            }

            forward_proposals! {
                find_by_id(id: ProposalId) -> Option<ProposalRow>;
                all() -> Vec<ProposalSummaryRow>;
                reject(id: ProposalId, issuer: &str, external_id: &str, comment: Option<&str>, at: OffsetDateTime) -> bool;
                claim_applying(id: ProposalId) -> bool;
                reconcile_applying_to_pending() -> i32;
                mark_applied(id: ProposalId, commit: Option<&str>, reason: Option<&str>, issuer: Option<&str>, external_id: Option<&str>, at: OffsetDateTime) -> bool;
                mark_conflicted(id: ProposalId, reason: Option<&str>, issuer: Option<&str>, external_id: Option<&str>, at: OffsetDateTime) -> bool;
                mark_failed(id: ProposalId, reason: &str, issuer: Option<&str>, external_id: Option<&str>, at: OffsetDateTime) -> bool;
                fail_conflicted(id: ProposalId, reason: &str, at: OffsetDateTime) -> bool;
                rebase_to_pending(id: ProposalId, base_hash: &str, diff: &str, path: &TreePath) -> bool;
                mark_pending_from_applying(id: ProposalId) -> bool;
                all_applying() -> Vec<ProposalRow>;
            }
        }

        struct HeldProposal {
            admission: Arc<HttpAdmission>,
            shutdown: CancellationToken,
            entered: Arc<Notify>,
            request_token: Arc<OnceLock<CancellationToken>>,
            release: mpsc::Sender<()>,
        }

        impl HeldProposal {
            async fn entered(&self) -> &CancellationToken {
                self.entered.notified().await;
                assert_eq!(self.admission.admitted_count(), 1);
                let token = self.request_token.get().expect("handler reached");
                assert!(!token.is_cancelled(), "tool was already cancelled at entry");
                token
            }

            async fn finish(self, harness: &McpHarness) -> Result<(), BoxError> {
                self.release.send(())?;
                while self.admission.admitted_count() != 0 {
                    sleep(Duration::from_millis(1)).await;
                }
                let rows = harness.proposal_rows()?;
                assert_eq!(rows.len(), 1);
                assert_eq!(rows[0].status, ProposalStatus::Pending);
                assert_eq!(rows[0].page_id, Some(harness.seed_page_id));
                assert_eq!(harness.proposal_content_bytes()?, EDITED_DOC.as_bytes());
                Ok(())
            }
        }

        fn with_held_proposal(
            test: impl AsyncFnOnce(Router, &McpHarness, HeldProposal) -> Result<(), BoxError>,
        ) -> Result<(), BoxError> {
            let entered = Arc::new(Notify::new());
            let insert_entered = entered.clone();
            let (release, receive) = mpsc::channel();
            let request_token = Arc::new(OnceLock::new());
            let observe = ToolObservation::Held(request_token.clone());
            mcp_connection_test(
                McpHarnessOptions {
                    proposal_repository_decorator: Some(Box::new(move |delegate| {
                        Arc::new(HeldInsert {
                            delegate,
                            entered: insert_entered,
                            release: Mutex::new(receive),
                        })
                    })),
                    ..McpHarnessOptions::default()
                },
                |parts, token| {
                    Ok(mcp_routes_with(parts.seal(), token, move |state| {
                        ObservingTool(build_plainbase_mcp_server(state), observe.clone())
                    })?)
                },
                async |router, harness, admission, shutdown| {
                    let held = HeldProposal {
                        admission,
                        shutdown,
                        entered,
                        request_token,
                        release,
                    };
                    // Dropping the sender on failure unblocks the insert even if the connection is gone.
                    timeout(DEADLINE, test(router, harness, held)).await?
                },
            )
        }

        fn proposal_request(
            harness: &McpHarness,
            path: DispatchPath,
        ) -> Result<Request, http::Error> {
            let body = json!({
                "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
                    "name": "propose_change",
                    "arguments": propose_args(&harness.seed_page_id.to_string(), &harness.seed_base_hash),
                },
            });
            path.tool_post(
                harness,
                &harness.propose_bearer,
                "propose_change",
                &body.to_string(),
            )
        }

        async fn write_post(
            stream: &mut (impl AsyncWrite + Unpin),
            request: Request,
        ) -> Result<(), BoxError> {
            let (parts, body) = request.into_parts();
            let bytes = body.collect().await?.to_bytes();
            let mut head = format!(
                "POST {} HTTP/1.1\r\nContent-Length: {}\r\n",
                parts.uri,
                bytes.len()
            );
            for (name, value) in &parts.headers {
                use std::fmt::Write as _;
                write!(head, "{name}: {}\r\n", value.to_str()?)?;
            }
            head.push_str("\r\n");
            stream.write_all(head.as_bytes()).await?;
            stream.write_all(&bytes).await?;
            Ok(())
        }

        fn check_disconnect(path: DispatchPath) -> Result<(), BoxError> {
            with_held_proposal(async |router, harness, held| {
                let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
                let (mut client, (server, peer)) = tokio::try_join!(
                    TcpStream::connect(listener.local_addr()?),
                    listener.accept(),
                )?;
                assert_eq!(peer.ip(), LOOPBACK);
                let mut connections = JoinSet::new();
                spawn_connection(&mut connections, router, server);
                let mut request = proposal_request(harness, path)?;
                request
                    .headers_mut()
                    .insert(header::HOST, listener.local_addr()?.to_string().parse()?);
                write_post(&mut client, request).await?;
                let token = held.entered().await;
                assert!(harness.proposal_rows()?.is_empty());
                client.shutdown().await?;
                drop(client);

                // Give the connection a turn to observe EOF while the result is still withheld.
                assert!(
                    timeout(Duration::from_millis(50), connections.join_next())
                        .await
                        .is_err()
                );
                assert!(!token.is_cancelled(), "disconnect cancelled a held tool");
                assert_eq!(held.admission.admitted_count(), 1);
                held.finish(harness).await?;
                // A closed peer may also make the eventual write fail at the server.
                let _connection_result = connections.join_next().await.expect("one connection")?;
                Ok(())
            })
        }

        #[test]
        fn a_real_socket_disconnect_leaves_the_headerless_tool_running() -> Result<(), BoxError> {
            check_disconnect(DispatchPath::Headerless)
        }

        #[test]
        fn a_real_socket_disconnect_leaves_the_per_request_tool_running() -> Result<(), BoxError> {
            check_disconnect(DispatchPath::PerRequest)
        }

        struct FailResponseWrite {
            stream: DuplexStream,
            fail: oneshot::Receiver<()>,
        }

        impl AsyncRead for FailResponseWrite {
            fn poll_read(
                mut self: Pin<&mut Self>,
                cx: &mut Context<'_>,
                buf: &mut ReadBuf<'_>,
            ) -> Poll<io::Result<()>> {
                Pin::new(&mut self.stream).poll_read(cx, buf)
            }
        }

        impl AsyncWrite for FailResponseWrite {
            fn poll_write(
                mut self: Pin<&mut Self>,
                cx: &mut Context<'_>,
                _: &[u8],
            ) -> Poll<io::Result<usize>> {
                std::task::ready!(Pin::new(&mut self.fail).poll(cx)).map_err(io::Error::other)?;
                Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "injected MCP response write",
                )))
            }

            fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
                Pin::new(&mut self.stream).poll_flush(cx)
            }

            fn poll_shutdown(
                mut self: Pin<&mut Self>,
                cx: &mut Context<'_>,
            ) -> Poll<io::Result<()>> {
                Pin::new(&mut self.stream).poll_shutdown(cx)
            }
        }

        #[test]
        fn a_failed_response_write_cancels_the_token_but_the_held_hop_finishes()
        -> Result<(), BoxError> {
            with_held_proposal(async |router, harness, held| {
                let (mut client, stream) = tokio::io::duplex(4096);
                let (fail, signal) = oneshot::channel();
                let mut connections = JoinSet::new();
                spawn_connection(
                    &mut connections,
                    router,
                    FailResponseWrite {
                        stream,
                        fail: signal,
                    },
                );
                write_post(
                    &mut client,
                    proposal_request(harness, DispatchPath::Headerless)?,
                )
                .await?;
                let token = held.entered().await;
                fail.send(()).expect("response transport still open");
                let error = connections
                    .join_next()
                    .await
                    .expect("one connection")?
                    .expect_err("injected response write should fail Hyper");
                let source = error
                    .source()
                    .and_then(|cause| cause.downcast_ref::<io::Error>())
                    .expect("Hyper surfaced the transport I/O error");
                assert_eq!(source.kind(), io::ErrorKind::BrokenPipe);
                assert_eq!(source.to_string(), "injected MCP response write");
                token.cancelled().await;
                assert_eq!(held.admission.admitted_count(), 1);
                assert!(harness.proposal_rows()?.is_empty());
                assert_eq!(client.read_to_end(&mut Vec::new()).await?, 0);
                held.finish(harness).await
            })
        }

        #[test]
        fn posted_cancellation_is_accepted_and_the_original_result_still_arrives()
        -> Result<(), BoxError> {
            with_held_proposal(async |router, harness, held| {
                let (client, server) = tokio::io::duplex(4096);
                let (cancel_client, cancel_server) = tokio::io::duplex(4096);
                let mut connections = JoinSet::new();
                spawn_connection(&mut connections, router.clone(), server);
                spawn_connection(&mut connections, router, cancel_server);
                let post =
                    mcp_http1_request(client, proposal_request(harness, DispatchPath::PerRequest)?);
                let notification = harness.rpc_request(
                Some(&harness.propose_bearer),
                Body::from(r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1}}"#),
            )?;
                let cancel = async {
                    let token = held.entered().await;
                    let response = mcp_http1_request(cancel_client, notification).await?;
                    assert_eq!(response.status, StatusCode::ACCEPTED);
                    assert!(response.body.is_empty());
                    assert!(
                        !token.is_cancelled(),
                        "notification cancelled the other POST"
                    );
                    assert_eq!(held.admission.admitted_count(), 1);
                    assert!(harness.proposal_rows()?.is_empty());
                    held.finish(harness).await
                };
                let (response, ()) = tokio::try_join!(post, cancel)?;
                let result = response.rpc_result(1)?;
                assert!(!is_err(&result), "{result}");
                let created: Value = serde_json::from_str(text(&result))?;
                let rows = harness.proposal_rows()?;
                assert_eq!(created["status"], "PENDING");
                assert_eq!(created["id"], rows[0].id.value().to_string());
                while let Some(connection) = connections.join_next().await {
                    connection??;
                }
                Ok(())
            })
        }

        #[test]
        fn forced_close_lets_a_started_tool_finish_without_delivering_a_response()
        -> Result<(), BoxError> {
            with_held_proposal(async |router, harness, held| {
                let (mut client, server) = tokio::io::duplex(4096);
                let mut connections = JoinSet::new();
                spawn_connection(&mut connections, router, server);
                write_post(
                    &mut client,
                    proposal_request(harness, DispatchPath::PerRequest)?,
                )
                .await?;
                held.entered().await;
                assert!(harness.proposal_rows()?.is_empty());

                held.admission.force();
                connections.abort_all();
                let stopped = connections
                    .join_next()
                    .await
                    .expect("one connection")
                    .expect_err("forced close dropped the connection future");
                assert!(stopped.is_cancelled());
                assert!(!held.shutdown.is_cancelled());
                held.shutdown.cancel();

                assert_eq!(
                    client.read_to_end(&mut Vec::new()).await?,
                    0,
                    "no HTTP status line"
                );
                assert_eq!(held.admission.admitted_count(), 1);
                held.finish(harness).await
            })
        }
    }
}
