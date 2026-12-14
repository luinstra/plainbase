//! MCP discussion tools share REST read results and enforce root policy and agent modes.

pub mod support;

use std::collections::{BTreeSet, HashMap};
use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, PoisonError};

use axum::{Router, body::Body};
use http::{Request, StatusCode, header};
use plainbase_domain::compat::Clock;
use plainbase_domain::discussion::{CommentId, DiscussionId};
use plainbase_domain::root::RootName;
use plainbase_http::mcp::MCP_PATH;
use serde_json::{Value, json, value::RawValue};
use time::{Date, Duration, Month, OffsetDateTime, Time};

use support::mcp::{
    McpHarness, McpHarnessOptions, McpResponse, mcp_http1_request, mcp_module, mcp_router_test,
    serve_mcp_connection,
};
use support::mcp_result::{is_err, text};
use support::rest::BoxError;
use support::rest_auth::primitive_content;

pub const ENFORCEMENT_MODES: [bool; 2] = [true, false];

#[derive(Debug)]
pub struct MutableAuthClock(Mutex<OffsetDateTime>);

impl MutableAuthClock {
    pub fn new(start: OffsetDateTime) -> Self {
        Self(Mutex::new(start))
    }

    pub fn advance(&self) {
        let mut current = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *current = current.saturating_add(Duration::seconds(5));
    }
}

impl Clock for MutableAuthClock {
    fn now(&self) -> OffsetDateTime {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub fn anchor(hash: &str) -> Value {
    json!({"kind": "page", "content_hash": hash})
}

pub fn start(page: &str, hash: &str, root: Option<&str>) -> Value {
    let mut arguments = json!({"page_id": page, "anchor": anchor(hash), "body": "  first 😀  "});
    if let Some(root) = root {
        arguments["root"] = json!(root);
    }
    arguments
}

pub fn id(result: &str) -> io::Result<String> {
    let result: HashMap<String, &RawValue> = serde_json::from_str(result)?;
    match result.get("id").map(|value| value.get()) {
        Some(value) if value.starts_with('"') => Ok(serde_json::from_str(value)?),
        Some(value) if !value.starts_with(['[', '{']) => Ok(value.to_owned()),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a JSON primitive for id",
        )),
    }
}

const DISCUSSION_ID: &str = "01900000-0000-7000-8000-000000000099";

struct Client<'a> {
    router: &'a Router,
    harness: &'a McpHarness,
    bearer: &'a str,
}

impl Client<'_> {
    async fn request(&self, request: Request<Body>) -> Result<McpResponse, BoxError> {
        let (client, server) = tokio::io::duplex(4096);
        let serve = async {
            serve_mcp_connection(self.router.clone(), IpAddr::V4(Ipv4Addr::LOCALHOST), server)
                .await
                .map_err(BoxError::from)
        };
        let (response, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::try_join!(mcp_http1_request(client, request), serve)
        })
        .await??;
        Ok(response)
    }

    async fn post_rpc(&self, body: &str) -> Result<Value, BoxError> {
        let request = self
            .harness
            .rpc_request(Some(self.bearer), Body::from(body.to_owned()))?;
        self.request(request).await?.rpc_result(1)
    }

    async fn call_response(&self, name: &str, args: Value) -> Result<McpResponse, BoxError> {
        self.request(self.harness.tool_request(self.bearer, name, args)?)
            .await
    }

    async fn call(&self, name: &str, args: Value) -> Result<Value, BoxError> {
        self.call_response(name, args).await?.rpc_result(1)
    }

    async fn get(&self, path: &str) -> Result<McpResponse, BoxError> {
        let request = Request::get(path)
            .header(header::HOST, "127.0.0.1")
            .header(header::CONNECTION, "close")
            .header(header::AUTHORIZATION, format!("Bearer {}", self.bearer))
            .body(Body::empty())?;
        self.request(request).await
    }

    async fn post(&self, path: &str, body: &Value) -> Result<McpResponse, BoxError> {
        let request = Request::post(path)
            .header(header::HOST, "127.0.0.1")
            .header(header::CONNECTION, "close")
            .header(header::AUTHORIZATION, format!("Bearer {}", self.bearer))
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))?;
        self.request(request).await
    }

    fn start_args(&self, root: Option<&str>) -> Value {
        start(
            &self.harness.seed_page_id.value(),
            &self.harness.seed_base_hash,
            root,
        )
    }
}

fn discussion_test(
    options: McpHarnessOptions,
    test: impl AsyncFnOnce(&Client<'_>, &McpHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    mcp_router_test(options, mcp_module, async |router, harness| {
        let client = Client {
            router: &router,
            harness,
            bearer: &harness.propose_bearer,
        };
        test(&client, harness).await
    })
}

#[track_caller]
fn assert_unauthorized_without_candidates(response: &McpResponse) {
    assert_eq!(response.status, StatusCode::UNAUTHORIZED);
    assert!(!response.body.contains("candidates"), "{}", response.body);
}

#[track_caller]
fn schema_primitive_content(value: &Value) -> String {
    assert!(
        !value.is_object() && !value.is_array(),
        "expected a JSON primitive"
    );
    match value {
        Value::String(text) => text.clone(),
        literal => literal.to_string(),
    }
}

#[test]
fn all_four_tools_honor_configured_disable_without_consulting_an_excluded_sync_root()
-> Result<(), BoxError> {
    discussion_test(
        McpHarnessOptions {
            discussions_enabled: false,
            ..McpHarnessOptions::default()
        },
        async |client, harness| {
            let discussion = DiscussionId::require(DISCUSSION_ID)?;
            let comment = CommentId::require("01900000-0000-7000-8000-000000000098")?;
            let before = harness
                .discussions
                .seed_disabled_thread(discussion.clone(), comment)?;
            let reads = [
                client
                    .call("list_discussions", json!({"root": "docs"}))
                    .await?,
                client
                    .call(
                        "list_discussions",
                        json!({"page_id": harness.seed_page_id.value()}),
                    )
                    .await?,
                client
                    .call(
                        "get_discussion",
                        json!({"id": DISCUSSION_ID, "root": "docs"}),
                    )
                    .await?,
            ];
            for result in reads {
                assert!(!is_err(&result), "{result}");
                let message = text(&result);
                assert!(message.contains("disabled_by_config"), "{message}");
                assert!(
                    message.contains(r#""discussions_available":false"#),
                    "{message}"
                );
                assert!(!message.contains("Preserved comment"), "{message}");
            }
            let bare_args = json!({"id": DISCUSSION_ID});
            let bare_get = client.call("get_discussion", bare_args).await?;
            assert!(
                text(&bare_get).contains("discussion_not_found"),
                "{bare_get}"
            );
            assert!(harness.discussions.audit_rows()?.is_empty());

            let writes = [
                client
                    .call("start_discussion", client.start_args(None))
                    .await?,
                client
                    .call(
                        "add_comment",
                        json!({"id": DISCUSSION_ID, "root": "docs", "body": "reply"}),
                    )
                    .await?,
            ];
            for result in writes {
                assert!(is_err(&result), "{result}");
                assert!(text(&result).contains("discussions_disabled"), "{result}");
            }
            let audit = harness.discussions.audit_rows()?;
            let decisions: Vec<_> = audit.iter().map(|row| row.decision.as_str()).collect();
            assert_eq!(decisions, ["denied", "denied"]);

            let bare_comment = client
                .call("add_comment", json!({"id": DISCUSSION_ID, "body": "reply"}))
                .await?;
            assert!(
                text(&bare_comment).contains("discussion_not_found"),
                "{bare_comment}"
            );
            assert_eq!(harness.discussions.audit_rows()?[0].decision, "allowed");
            assert_eq!(harness.discussions.store_calls.load(Ordering::SeqCst), 0);
            assert_eq!(harness.discussions.thread_bytes(&discussion)?, before);
            Ok(())
        },
    )
}

#[test]
fn should_advertise_bounded_closed_discussion_schemas_over_list_tools() -> Result<(), BoxError> {
    discussion_test(McpHarnessOptions::default(), async |client, _| {
        let result = client
            .post_rpc(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#)
            .await?;
        let tools: HashMap<_, _> = result["tools"]
            .as_array()
            .expect("registered tool list")
            .iter()
            .map(|tool| {
                (
                    tool["name"].as_str().expect("tool name"),
                    &tool["inputSchema"],
                )
            })
            .collect();
        let list = tools["list_discussions"];
        let props = list["properties"].as_object().expect("list properties");
        let keys: BTreeSet<_> = props.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            BTreeSet::from(["page_id", "root", "state", "cursor", "limit"])
        );
        assert_eq!(schema_primitive_content(&props["limit"]["minimum"]), "1");
        assert_eq!(schema_primitive_content(&props["limit"]["maximum"]), "200");
        assert_eq!(list["required"], json!([]));
        assert_eq!(tools["get_discussion"]["required"], json!(["id"]));
        let start = tools["start_discussion"];
        assert_eq!(start["required"], json!(["page_id", "anchor", "body"]));
        assert_eq!(tools["add_comment"]["required"], json!(["id", "body"]));
        let alternatives = start["properties"]["anchor"]["oneOf"]
            .as_array()
            .expect("anchor alternatives");
        assert_eq!(alternatives.len(), 3);
        for alternative in alternatives {
            assert_eq!(
                schema_primitive_content(&alternative["additionalProperties"]),
                "false"
            );
        }
        assert_eq!(
            schema_primitive_content(&alternatives[2]["properties"]["block_start"]["minimum"]),
            "0"
        );
        Ok(())
    })
}

#[test]
fn should_share_list_and_detail_bytes_with_rest_and_expose_immediate_mcp_writes()
-> Result<(), BoxError> {
    discussion_test(McpHarnessOptions::default(), async |client, harness| {
        let page = harness.seed_page_id.value();
        let started = client
            .call("start_discussion", client.start_args(None))
            .await?;
        assert!(!is_err(&started), "{started}");
        let created: Value = serde_json::from_str(text(&started))?;
        let discussion_id = created["id"].as_str().expect("discussion id");
        assert_eq!(
            created["comment_id"],
            "01900000-0000-7000-8000-000000000065"
        );
        assert!(created.get("commit").is_some(), "{created}");

        let page_list = client
            .call("list_discussions", json!({"page_id": page, "limit": 1}))
            .await?;
        assert_eq!(
            text(&page_list),
            client
                .get(&format!("/api/v1/pages/{page}/discussions?limit=1"))
                .await?
                .body
        );
        let root_list = client
            .call("list_discussions", json!({"root": "docs", "limit": 1}))
            .await?;
        assert_eq!(
            text(&root_list),
            client
                .get("/api/v1/discussions?root=docs&limit=1")
                .await?
                .body
        );
        let detail_path = format!("/api/v1/discussions/{discussion_id}");
        let detail = client
            .call("get_discussion", json!({"id": discussion_id, "limit": 1}))
            .await?;
        assert_eq!(
            text(&detail),
            client.get(&format!("{detail_path}?limit=1")).await?.body
        );

        let comment = client
            .call(
                "add_comment",
                json!({"id": discussion_id, "body": "second 日本語"}),
            )
            .await?;
        assert!(!is_err(&comment), "{comment}");
        let comment_body: Value = serde_json::from_str(text(&comment))?;
        assert_eq!(comment_body["id"], discussion_id);
        assert_eq!(
            comment_body["comment_id"],
            "01900000-0000-7000-8000-000000000066"
        );
        let detail = client
            .call("get_discussion", json!({"id": discussion_id, "limit": 7}))
            .await?;
        assert_eq!(
            text(&detail),
            client.get(&format!("{detail_path}?limit=7")).await?.body
        );
        let body: Value = serde_json::from_str(text(&detail))?;
        let comments = body["comments"].as_array().expect("comments");
        assert_eq!(comments.len(), 2);
        assert_eq!(comments[0]["markdown"], "  first 😀  ");
        assert_eq!(comments[1]["markdown"], "second 日本語");
        assert_eq!(comments[1]["author"]["kind"], "agent");

        let first_window = client
            .call("get_discussion", json!({"id": discussion_id, "limit": 1}))
            .await?;
        let cursor = primitive_content(text(&first_window).as_bytes(), &[], "next")?;
        let next_window = client
            .call(
                "get_discussion",
                json!({"id": discussion_id, "limit": 1, "cursor": cursor}),
            )
            .await?;
        assert_eq!(
            text(&next_window),
            client
                .get(&format!("{detail_path}?limit=1&cursor={cursor}"))
                .await?
                .body
        );
        assert_eq!(
            harness
                .discussions
                .audit_rows()?
                .iter()
                .filter(|row| row.action == "DISCUSS")
                .count(),
            2
        );
        Ok(())
    })
}

#[test]
fn should_store_the_last_decoded_duplicate_body_through_the_mcp_parser_and_guarded_facade()
-> Result<(), BoxError> {
    discussion_test(McpHarnessOptions::default(), async |client, harness| {
        // A raw POST keeps both keys until the production decoder sees them.
        let request = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/mcp/discussion-duplicate-body.json"
        ))
        .replace("@page@", &harness.seed_page_id.value())
        .replace("@hash@", &harness.seed_base_hash);
        assert_eq!(request.matches(r#""body":"#).count(), 2);
        let created = client.post_rpc(&request).await?;
        assert!(!is_err(&created), "{created}");
        let detail = client
            .call("get_discussion", json!({"id": id(text(&created))?}))
            .await?;
        let detail: Value = serde_json::from_str(text(&detail))?;
        assert_eq!(detail["comments"][0]["markdown"], "  final 😀  ");
        Ok(())
    })
}

fn recheck_agent_modes(enforced: bool) -> Result<(), BoxError> {
    discussion_test(
        McpHarnessOptions {
            enforced,
            ..McpHarnessOptions::default()
        },
        async |client, harness| {
            let read_only = Client {
                bearer: &harness.read_only_bearer,
                ..*client
            };
            for args in [
                json!({"page_id": harness.seed_page_id.value()}),
                json!({"root": "docs"}),
            ] {
                let result = read_only.call("list_discussions", args).await?;
                assert!(!is_err(&result), "{result}");
            }
            let started = read_only
                .call("start_discussion", client.start_args(None))
                .await?;
            assert!(text(&started).contains("forbidden"), "{started}");
            let comment = read_only
                .call("add_comment", json!({"id": DISCUSSION_ID, "body": "reply"}))
                .await?;
            assert!(text(&comment).contains("forbidden"), "{comment}");

            for bearer in [&harness.propose_bearer, &harness.commit_bearer] {
                let writer = Client { bearer, ..*client };
                let started = writer
                    .call("start_discussion", client.start_args(None))
                    .await?;
                assert!(!is_err(&started), "{started}");
                let discussion_id = id(text(&started))?;
                let detail = writer
                    .call("get_discussion", json!({"id": discussion_id}))
                    .await?;
                assert!(!is_err(&detail), "{detail}");
                let comment = writer
                    .call("add_comment", json!({"id": discussion_id, "body": "reply"}))
                    .await?;
                assert!(!is_err(&comment), "{comment}");
            }
            assert_eq!(
                harness
                    .discussions
                    .audit_rows()?
                    .iter()
                    .filter(|row| row.action == "DISCUSS")
                    .count(),
                6
            );
            Ok(())
        },
    )
}

#[test]
fn should_recheck_agent_modes_for_discussion_reads_and_writes_with_enforced_true()
-> Result<(), BoxError> {
    recheck_agent_modes(ENFORCEMENT_MODES[0])
}

#[test]
fn should_recheck_agent_modes_for_discussion_reads_and_writes_with_enforced_false()
-> Result<(), BoxError> {
    recheck_agent_modes(ENFORCEMENT_MODES[1])
}

#[test]
fn should_refuse_revoked_sessions_without_candidates_or_existence_details() -> Result<(), BoxError>
{
    discussion_test(McpHarnessOptions::default(), async |client, harness| {
        let before = client
            .call("list_discussions", json!({"root": "docs"}))
            .await?;
        assert!(!is_err(&before), "{before}");
        let calls = harness.discussions.calls.load(Ordering::SeqCst);
        harness.revoke_propose_token()?;

        for (name, args) in [
            (
                "list_discussions",
                json!({"page_id": harness.seed_page_id.value()}),
            ),
            ("get_discussion", json!({"id": DISCUSSION_ID})),
            ("start_discussion", client.start_args(None)),
            ("add_comment", json!({"id": DISCUSSION_ID, "body": "reply"})),
        ] {
            assert_unauthorized_without_candidates(&client.call_response(name, args).await?);
        }
        // Each POST authenticates before dispatch, so there are no facade audit rows for the refused writes.
        assert_eq!(harness.discussions.calls.load(Ordering::SeqCst), calls);
        assert!(harness.discussions.audit_rows()?.is_empty());
        assert_eq!(client.get(MCP_PATH).await?.status, StatusCode::UNAUTHORIZED);
        Ok(())
    })
}

#[test]
fn should_cap_all_four_decoded_argument_objects_before_facade_entry() -> Result<(), BoxError> {
    discussion_test(
        McpHarnessOptions {
            write_body_cap: Some(80),
            ..McpHarnessOptions::default()
        },
        async |client, harness| {
            let padding = "😀".repeat(40);
            let input = include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/mcp/discussion-argument-cap.json"
            ));
            let cases: Vec<(String, Value)> =
                serde_json::from_str(&input.replace("@padding@", &padding))?;
            assert_eq!(cases.len(), 4);
            for (tool, args) in cases {
                let result = client.call(&tool, args).await?;
                assert!(is_err(&result), "{tool}: {result}");
                let message = text(&result);
                assert!(message.contains("body_too_large"), "{tool}: {message}");
                assert!(message.contains("80 byte"), "{tool}: {message}");
            }
            assert!(harness.discussions.audit_rows()?.is_empty());
            assert_eq!(harness.discussions.calls.load(Ordering::SeqCst), 0);
            Ok(())
        },
    )
}

#[test]
fn should_reject_invalid_optional_fields_and_client_commit_before_the_facade()
-> Result<(), BoxError> {
    discussion_test(McpHarnessOptions::default(), async |client, harness| {
        let input = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/mcp/discussion-invalid-arguments.json"
        ))
        .replace("@page@", &harness.seed_page_id.value())
        .replace("@hash@", &harness.seed_base_hash);
        let cases: Vec<(String, Value, String)> = serde_json::from_str(&input)?;
        assert_eq!(cases.len(), 8);
        for (tool, args, code) in cases {
            let result = client.call(&tool, args).await?;
            assert!(is_err(&result), "{tool}: {result}");
            assert!(text(&result).contains(&code), "{tool}: {result}");
        }
        assert_eq!(harness.discussions.calls.load(Ordering::SeqCst), 0);
        assert!(harness.discussions.audit_rows()?.is_empty());
        Ok(())
    })
}

fn with_other_claim(
    test: impl AsyncFnOnce(&Client<'_>, &McpHarness, &RootName) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let other = RootName::require("other")?;
    discussion_test(
        McpHarnessOptions {
            ambiguous_roots: vec![RootName::PRIMARY, other.clone()],
            ..McpHarnessOptions::default()
        },
        async |client, harness| test(client, harness, &other).await,
    )
}

#[track_caller]
fn assert_candidate_roots(message: &str) -> Result<(), BoxError> {
    let body: Value = serde_json::from_str(message)?;
    let roots: Vec<_> = body["candidates"]
        .as_array()
        .expect("candidate array")
        .iter()
        .map(|candidate| candidate["root"].as_str().expect("candidate root"))
        .collect();
    assert_eq!(roots, ["docs", "other"]);
    Ok(())
}

#[test]
fn should_carry_authorized_page_and_discussion_candidates_and_honor_retry_pins()
-> Result<(), BoxError> {
    with_other_claim(async |client, harness, other| {
        let page = harness.seed_page_id.value();
        let page_args = json!({"page_id": page});
        let ambiguous_list = client.call("list_discussions", page_args.clone()).await?;
        assert!(is_err(&ambiguous_list), "{ambiguous_list}");
        let message = text(&ambiguous_list);
        assert!(message.contains(r#""candidates""#), "{message}");
        assert_candidate_roots(message)?;
        assert!(message.contains("multiple root candidates"), "{message}");

        let ambiguous_start = client
            .call("start_discussion", client.start_args(None))
            .await?;
        assert!(is_err(&ambiguous_start), "{ambiguous_start}");
        let body: Value = serde_json::from_str(text(&ambiguous_start))?;
        assert_eq!(body["code"], "ambiguous_page_id");
        assert_eq!(
            harness.discussions.audit_rows()?[0].resource,
            format!("{page}/discussions")
        );
        let started = client
            .call("start_discussion", client.start_args(Some("docs")))
            .await?;
        assert!(!is_err(&started), "{started}");
        let discussion_id = id(text(&started))?;
        harness
            .discussions
            .duplicate_to(&DiscussionId::require(&discussion_id)?, other)?;

        let ambiguous_get = client
            .call("get_discussion", json!({"id": discussion_id}))
            .await?;
        assert!(is_err(&ambiguous_get), "{ambiguous_get}");
        assert_candidate_roots(text(&ambiguous_get))?;
        let comment_args = json!({"id": discussion_id, "body": "reply"});
        let ambiguous_comment = client.call("add_comment", comment_args.clone()).await?;
        assert!(is_err(&ambiguous_comment), "{ambiguous_comment}");
        let body: Value = serde_json::from_str(text(&ambiguous_comment))?;
        assert_eq!(body["code"], "ambiguous_discussion_id");
        let resource = format!("discussion/{discussion_id}/comment");
        assert_eq!(harness.discussions.audit_rows()?[0].resource, resource);
        for root in ["docs", "other"] {
            let detail = client
                .call("get_discussion", json!({"id": discussion_id, "root": root}))
                .await?;
            assert!(!is_err(&detail), "{detail}");
        }
        let comment = client
            .call(
                "add_comment",
                json!({"id": discussion_id, "root": "other", "body": "reply"}),
            )
            .await?;
        assert!(!is_err(&comment), "{comment}");
        let audit = harness.discussions.audit_rows()?;
        assert_eq!(audit[0].resource, format!("other:{resource}"));
        let calls = harness.discussions.calls.load(Ordering::SeqCst);

        harness.revoke_propose_token()?;
        for (name, args) in [
            ("list_discussions", page_args),
            ("get_discussion", json!({"id": discussion_id})),
            ("start_discussion", client.start_args(None)),
            ("add_comment", comment_args),
        ] {
            assert_unauthorized_without_candidates(&client.call_response(name, args).await?);
        }
        assert_eq!(harness.discussions.audit_rows()?, audit);
        assert_eq!(harness.discussions.calls.load(Ordering::SeqCst), calls);
        Ok(())
    })
}

#[test]
fn should_defer_unregistered_root_errors_until_the_write_gate_and_hide_them_after_revocation()
-> Result<(), BoxError> {
    discussion_test(McpHarnessOptions::default(), async |client, harness| {
        let active = client
            .call("start_discussion", client.start_args(Some("ghost")))
            .await?;
        assert!(is_err(&active), "{active}");
        assert!(text(&active).contains("invalid_root"), "{active}");
        let audit = harness.discussions.audit_rows()?;
        assert_eq!(audit.len(), 1);
        assert_eq!(audit[0].decision, "allowed");
        let calls = harness.discussions.calls.load(Ordering::SeqCst);

        harness.revoke_propose_token()?;
        let revoked = client
            .call_response("start_discussion", client.start_args(Some("ghost")))
            .await?;
        assert_eq!(revoked.status, StatusCode::UNAUTHORIZED);
        assert!(!revoked.body.contains("ghost"), "{}", revoked.body);
        assert_eq!(harness.discussions.audit_rows()?, audit);
        assert_eq!(harness.discussions.calls.load(Ordering::SeqCst), calls);
        Ok(())
    })
}

#[test]
fn should_not_offer_retry_candidates_when_another_claimant_cannot_be_inspected()
-> Result<(), BoxError> {
    with_other_claim(async |client, harness, other| {
        let started = client
            .call("start_discussion", client.start_args(Some("docs")))
            .await?;
        let discussion_id = id(text(&started))?;
        harness.mark_unavailable(other);
        let read = client
            .call("get_discussion", json!({"id": discussion_id}))
            .await?;
        let write = client
            .call("add_comment", json!({"id": discussion_id, "body": "reply"}))
            .await?;
        for result in [read, write] {
            assert!(is_err(&result), "{result}");
            let message = text(&result);
            assert!(message.contains("root_unavailable"), "{message}");
            assert!(!message.contains("candidates"), "{message}");
        }
        assert_eq!(
            harness.discussions.audit_rows()?[0].resource,
            format!("discussion/{discussion_id}/comment")
        );
        Ok(())
    })
}

#[test]
fn should_match_rest_refusal_codes_for_stale_pages_and_resolved_discussions() -> Result<(), BoxError>
{
    discussion_test(McpHarnessOptions::default(), async |client, harness| {
        let page = harness.seed_page_id.value();
        let page_discussions = format!("/api/v1/pages/{page}/discussions");
        let stale_hash = format!("sha256:{}", "0".repeat(64));
        let mcp_stale = client
            .call("start_discussion", start(&page, &stale_hash, None))
            .await?;
        assert!(text(&mcp_stale).contains("page_changed"), "{mcp_stale}");
        let rest_stale = client
            .post(
                &page_discussions,
                &json!({"anchor": anchor(&stale_hash), "body": "  first 😀  "}),
            )
            .await?;
        assert!(rest_stale.body.contains("page_changed"), "{rest_stale:?}");

        let quote = json!({
            "kind": "quote", "content_hash": harness.seed_base_hash, "selected_text": "absent quote",
            "block_start": 0, "block_end": 1,
        });
        let mcp_anchor = client
            .call(
                "start_discussion",
                json!({"page_id": page, "anchor": quote, "body": "question"}),
            )
            .await?;
        let rest_anchor = client
            .post(
                &page_discussions,
                &json!({"anchor": quote, "body": "question"}),
            )
            .await?;
        let mcp_anchor_json: Value = serde_json::from_str(text(&mcp_anchor))?;
        let rest_anchor_json: Value = serde_json::from_str(&rest_anchor.body)?;
        assert_eq!(
            mcp_anchor_json["error"]
                .get("code")
                .expect("MCP error.code"),
            rest_anchor_json["error"]
                .get("code")
                .expect("REST error.code")
        );
        assert!(text(&mcp_anchor).contains("invalid_anchor"), "{mcp_anchor}");

        let started = client
            .call("start_discussion", client.start_args(None))
            .await?;
        let discussion_id = id(text(&started))?;
        let discussion = format!("/api/v1/discussions/{discussion_id}");
        client
            .post(&format!("{discussion}/resolve"), &json!({}))
            .await?;
        let mcp_resolved = client
            .call("add_comment", json!({"id": discussion_id, "body": "reply"}))
            .await?;
        assert!(is_err(&mcp_resolved), "{mcp_resolved}");
        let rest_resolved = client
            .post(&format!("{discussion}/comments"), &json!({"body": "reply"}))
            .await?;
        let mcp_resolved_json: Value = serde_json::from_str(text(&mcp_resolved))?;
        let rest_resolved_json: Value = serde_json::from_str(&rest_resolved.body)?;
        assert_eq!(
            mcp_resolved_json["error"]
                .get("code")
                .expect("MCP error.code"),
            rest_resolved_json["error"]
                .get("code")
                .expect("REST error.code")
        );
        Ok(())
    })
}

#[test]
fn should_deny_all_four_grammar_valid_calls_after_an_open_session_expires() -> Result<(), BoxError>
{
    let clock = Arc::new(MutableAuthClock::new(OffsetDateTime::new_utc(
        Date::from_calendar_date(2026, Month::September, 28)?,
        Time::from_hms(12, 0, 0)?,
    )));
    let other = RootName::require("other")?;
    mcp_router_test(
        McpHarnessOptions {
            ambiguous_roots: vec![RootName::PRIMARY, other.clone()],
            auth_clock: clock.clone(),
            ..McpHarnessOptions::default()
        },
        mcp_module,
        async |router, harness| {
            let bearer = harness.mint_expiring_bearer(std::time::Duration::from_secs(4))?;
            let client = Client {
                router: &router,
                harness,
                bearer: &bearer,
            };
            let list = client
                .call("list_discussions", json!({"root": "docs"}))
                .await?;
            assert!(!is_err(&list), "{list}");
            let started = client
                .call("start_discussion", client.start_args(Some("docs")))
                .await?;
            let discussion_id = id(text(&started))?;
            harness
                .discussions
                .duplicate_to(&DiscussionId::require(&discussion_id)?, &other)?;
            let calls = harness.discussions.calls.load(Ordering::SeqCst);
            let audit = harness.discussions.audit_rows()?;
            clock.advance();

            // Every POST authenticates again, so expired writes never reach the discussion audit.
            for (name, args) in [
                (
                    "list_discussions",
                    json!({"page_id": harness.seed_page_id.value()}),
                ),
                ("get_discussion", json!({"id": discussion_id})),
                ("start_discussion", client.start_args(None)),
                ("add_comment", json!({"id": discussion_id, "body": "reply"})),
            ] {
                assert_unauthorized_without_candidates(&client.call_response(name, args).await?);
            }
            assert_eq!(client.get(MCP_PATH).await?.status, StatusCode::UNAUTHORIZED);
            assert_eq!(harness.discussions.calls.load(Ordering::SeqCst), calls);
            assert_eq!(harness.discussions.audit_rows()?, audit);
            Ok(())
        },
    )
}

#[test]
fn should_keep_safe_read_failures_inside_an_open_sse_session() -> Result<(), BoxError> {
    discussion_test(McpHarnessOptions::default(), async |client, harness| {
        let started = client
            .call("start_discussion", client.start_args(None))
            .await?;
        let discussion_id = id(text(&started))?;
        let args = json!({"id": discussion_id});

        harness
            .discussions
            .fail_detail_listing(DiscussionId::require(&discussion_id)?);
        let unreadable = client.call("get_discussion", args.clone()).await?;
        assert!(is_err(&unreadable), "{unreadable}");
        assert!(
            text(&unreadable).contains("content_unreadable"),
            "{unreadable}"
        );
        assert!(!text(&unreadable).contains("private disk"), "{unreadable}");

        harness.discussions.fail_next_detail_unexpectedly();
        let internal = client.call("get_discussion", args).await?;
        assert!(is_err(&internal), "{internal}");
        assert!(text(&internal).contains("internal"), "{internal}");
        assert!(!text(&internal).contains("private test"), "{internal}");
        let list = client
            .call("list_discussions", json!({"root": "docs"}))
            .await?;
        assert!(!is_err(&list), "{list}");
        Ok(())
    })
}

#[test]
fn should_preserve_exclusive_cursors_and_advancing_empty_filtered_root_pages()
-> Result<(), BoxError> {
    discussion_test(McpHarnessOptions::default(), async |client, harness| {
        for _ in 0..5 {
            let started = client
                .call("start_discussion", client.start_args(None))
                .await?;
            assert!(!is_err(&started), "{started}");
        }

        let first = client
            .call(
                "list_discussions",
                json!({"root": "docs", "state": "exact", "limit": 1}),
            )
            .await?;
        let first_body: Value = serde_json::from_str(text(&first))?;
        assert_eq!(first_body["discussions"].as_array().map(Vec::len), Some(0));
        let next = primitive_content(text(&first).as_bytes(), &[], "next")?;
        let after_empty = client
            .call(
                "list_discussions",
                json!({"root": "docs", "state": "exact", "limit": 1, "cursor": next}),
            )
            .await?;
        let rest_empty = client
            .get(&format!(
                "/api/v1/discussions?root=docs&state=exact&limit=1&cursor={next}"
            ))
            .await?;
        assert_eq!(text(&after_empty), rest_empty.body);

        let page = harness.seed_page_id.value();
        let list = client
            .call("list_discussions", json!({"page_id": page, "limit": 1}))
            .await?;
        let one: Value = serde_json::from_str(text(&list))?;
        assert_eq!(one["discussions"].as_array().map(Vec::len), Some(1));
        let next = primitive_content(text(&list).as_bytes(), &[], "next")?;
        let after_one = client
            .call(
                "list_discussions",
                json!({"page_id": page, "limit": 1, "cursor": next}),
            )
            .await?;
        let rest_page = client
            .get(&format!(
                "/api/v1/pages/{page}/discussions?limit=1&cursor={next}"
            ))
            .await?;
        assert_eq!(text(&after_one), rest_page.body);
        Ok(())
    })
}

#[test]
fn should_show_disabled_reads_without_opening_the_discussion_store() -> Result<(), BoxError> {
    discussion_test(
        McpHarnessOptions {
            editable: false,
            ..McpHarnessOptions::default()
        },
        async |client, harness| {
            let page = client
                .call(
                    "list_discussions",
                    json!({"page_id": harness.seed_page_id.value()}),
                )
                .await?;
            assert!(!is_err(&page), "{page}");
            let body: Value = serde_json::from_str(text(&page))?;
            assert_eq!(body["reason"], "read_only_root");
            let root = client
                .call("list_discussions", json!({"root": "docs"}))
                .await?;
            assert!(!is_err(&root), "{root}");
            let detail = client
                .call(
                    "get_discussion",
                    json!({"id": DISCUSSION_ID, "root": "docs"}),
                )
                .await?;
            assert!(!is_err(&detail), "{detail}");
            assert_eq!(harness.discussions.store_calls.load(Ordering::SeqCst), 0);

            let denied = client
                .call("start_discussion", client.start_args(None))
                .await?;
            assert!(text(&denied).contains("root_not_editable"), "{denied}");
            let audit = harness.discussions.audit_rows()?;
            assert_eq!(audit.len(), 1);
            assert_eq!(audit[0].decision, "denied");
            Ok(())
        },
    )
}

#[cfg(test)]
mod rust_only {
    use super::*;

    #[test]
    fn revoked_and_expired_requests_have_the_exact_unauthorized_body() -> Result<(), BoxError> {
        const UNAUTHORIZED_BODY: &str =
            r#"{"error":{"code":"unauthorized","message":"Authentication required"}}"#;
        let clock = Arc::new(MutableAuthClock::new(OffsetDateTime::UNIX_EPOCH));
        mcp_router_test(
            McpHarnessOptions {
                auth_clock: clock.clone(),
                ..McpHarnessOptions::default()
            },
            mcp_module,
            async |router, harness| {
                let expiring = harness.mint_expiring_bearer(std::time::Duration::from_secs(4))?;
                harness.revoke_propose_token()?;
                clock.advance();

                for bearer in [&harness.propose_bearer, &expiring] {
                    let client = Client {
                        router: &router,
                        harness,
                        bearer,
                    };
                    assert_eq!(client.get(MCP_PATH).await?.body, UNAUTHORIZED_BODY);
                    for (name, args) in [
                        (
                            "list_discussions",
                            json!({"page_id": harness.seed_page_id.value()}),
                        ),
                        ("get_discussion", json!({"id": DISCUSSION_ID})),
                        ("start_discussion", client.start_args(None)),
                        ("add_comment", json!({"id": DISCUSSION_ID, "body": "reply"})),
                        ("start_discussion", client.start_args(Some("ghost"))),
                    ] {
                        assert_eq!(
                            client.call_response(name, args).await?.body,
                            UNAUTHORIZED_BODY
                        );
                    }
                }
                Ok(())
            },
        )
    }

    #[test]
    fn schema_values_and_numeric_cursors_use_primitive_content() -> Result<(), BoxError> {
        assert_eq!(schema_primitive_content(&json!("1")), "1");
        assert_eq!(schema_primitive_content(&json!("false")), "false");
        assert_eq!(primitive_content(br#"{"next":42}"#, &[], "next")?, "42");
        Ok(())
    }
}
