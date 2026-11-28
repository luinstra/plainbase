//! Port of `server/src/test/kotlin/com/plainbase/frameworks/mcp/McpSurfaceTest.kt`.
//!
//! The original tools share guarded facades and response DTOs with REST. The six read/list/get tools
//! must match REST bytes, and proposal creation must match REST status and unified diff.

pub mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::Duration;

use axum::{Router, body::Body};
use http::{Request, header};
use indexmap::IndexMap;
use plainbase_domain::content::ContentPathPolicy;
use plainbase_protocol::{CANONICAL_PROPOSAL_ID, ProposeChangeResponse};
use serde_json::{Map, Value, json};

use support::mcp::{
    McpHarness, McpHarnessOptions, McpResponse, mcp_http1_request, mcp_module, mcp_router_test,
    mcp_test, serve_mcp_connection,
};
use support::mcp_result::{is_err, text};
use support::rest::BoxError;

const EDITED_PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/mcp/surface-edit.md"
));

#[derive(Debug, PartialEq)]
struct ToolSchema {
    schema: Option<String>,
    properties: Option<Map<String, Value>>,
    required: Option<Vec<String>>,
    defs: Option<Map<String, Value>>,
    schema_type: String,
}

impl ToolSchema {
    fn decode(value: Value) -> Result<Self, serde_json::Error> {
        let mut fields: Map<String, Value> = serde_json::from_value(value)?;
        Ok(Self {
            schema: serde_json::from_value(fields.remove("$schema").unwrap_or(Value::Null))?,
            properties: serde_json::from_value(fields.remove("properties").unwrap_or(Value::Null))?,
            required: serde_json::from_value(fields.remove("required").unwrap_or(Value::Null))?,
            defs: serde_json::from_value(fields.remove("$defs").unwrap_or(Value::Null))?,
            schema_type: serde_json::from_value(
                fields.remove("type").unwrap_or_else(|| json!("object")),
            )?,
        })
    }
}

fn frozen_schema(properties: &Value, required: &Value) -> Value {
    json!({"properties": properties, "required": required, "type": "object"})
}

pub fn old_schemas() -> Result<IndexMap<&'static str, Value>, serde_json::Error> {
    // Keep the expected schemas independent of the tool constants used by the server.
    let fixture: Map<String, Value> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/mcp/surface-schemas.json"
    )))?;
    assert_eq!(fixture.len(), 5);
    let schema = |name| {
        let fields = &fixture[name];
        frozen_schema(&fields["properties"], &fields["required"])
    };
    let page = schema("page");
    let schemas = IndexMap::from([
        ("search", schema("search")),
        ("read_page", page.clone()),
        ("get_page_metadata", page.clone()),
        ("validate_links", page),
        ("propose_change", schema("propose_change")),
        ("list_changes", schema("list_changes")),
        ("get_change", schema("get_change")),
    ]);
    assert_eq!(schemas.len(), 7);
    Ok(schemas)
}

pub fn propose_request(page_id: &str, base_hash: &str, content: Option<&str>) -> String {
    // REST's encoder includes the default null fields; the MCP argument map omits them.
    json!({
        "operation": "edit",
        "root": null,
        "page_id": page_id,
        "base_hash": base_hash,
        "target_path": null,
        "proposed_content": content.unwrap_or(EDITED_PAGE),
        "rationale": "improve",
    })
    .to_string()
}

pub fn propose_args(page_id: &str, base_hash: &str, content: Option<&str>) -> Value {
    json!({
        "operation": "edit",
        "page_id": page_id,
        "base_hash": base_hash,
        "proposed_content": content.unwrap_or(EDITED_PAGE),
        "rationale": "improve",
    })
}

struct Client<'a> {
    router: Router,
    harness: &'a McpHarness,
}

impl Client<'_> {
    async fn request(&self, request: Request<Body>) -> Result<McpResponse, BoxError> {
        // Drive the normal HTTP/1 connection without needing a listening socket for each case.
        let (client, server) = tokio::io::duplex(4096);
        let serve = async {
            serve_mcp_connection(self.router.clone(), IpAddr::V4(Ipv4Addr::LOCALHOST), server)
                .await
                .map_err(BoxError::from)
        };
        let (response, ()) = tokio::time::timeout(Duration::from_secs(15), async {
            tokio::try_join!(mcp_http1_request(client, request), serve)
        })
        .await??;
        Ok(response)
    }

    async fn call(&self, tool: &str, args: Value) -> Result<Value, BoxError> {
        let request = self
            .harness
            .tool_request(&self.harness.propose_bearer, tool, args)?;
        self.request(request).await?.rpc_result(1)
    }

    async fn rest_request(
        &self,
        request: http::request::Builder,
        body: Body,
    ) -> Result<String, BoxError> {
        let request = request
            .header(header::HOST, "127.0.0.1")
            .header(header::CONNECTION, "close")
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", self.harness.propose_bearer),
            )
            .body(body)?;
        Ok(self.request(request).await?.body)
    }

    async fn rest_get(&self, path: &str) -> Result<String, BoxError> {
        self.rest_request(Request::get(path), Body::empty()).await
    }

    async fn rest_post(&self, json: &str) -> Result<String, BoxError> {
        let request =
            Request::post("/api/v1/changes").header(header::CONTENT_TYPE, "application/json");
        self.rest_request(request, Body::from(json.to_owned()))
            .await
    }
}

fn surface_test(
    options: McpHarnessOptions,
    test: impl AsyncFnOnce(Client<'_>) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    mcp_router_test(options, mcp_module, async |router, harness| {
        test(Client { router, harness }).await
    })
}

fn raw_cases() -> Result<Value, serde_json::Error> {
    serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/mcp/surface-requests.json"
    )))
}

#[test]
fn the_tool_surface_has_the_seven_existing_and_four_discussion_tools() -> Result<(), BoxError> {
    surface_test(McpHarnessOptions::default(), async |client| {
        let request = client.harness.rpc_request(
            Some(&client.harness.propose_bearer),
            Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#),
        )?;
        let result = client.request(request).await?.rpc_result(1)?;
        let tools = result["tools"].as_array().expect("tools/list tools array");
        let schemas: IndexMap<_, _> = tools
            .iter()
            .map(|tool| {
                (
                    tool["name"].as_str().expect("tool name"),
                    &tool["inputSchema"],
                )
            })
            .collect();
        let names: BTreeSet<_> = schemas.keys().copied().collect();
        assert_eq!(
            names,
            BTreeSet::from([
                "search",
                "read_page",
                "get_page_metadata",
                "validate_links",
                "propose_change",
                "list_changes",
                "get_change",
                "list_discussions",
                "get_discussion",
                "start_discussion",
                "add_comment",
            ])
        );
        for absent in [
            "read_section",
            "read_file",
            "approve",
            "reject",
            "rebase",
            "anchor_preview",
            "edit_comment",
            "retract_comment",
            "resolve_discussion",
            "reopen_discussion",
            "reattach_discussion",
            "purge_comment",
        ] {
            assert!(!names.contains(absent), "unexpected tool: {absent}");
        }
        for (name, expected) in old_schemas()? {
            let actual = ToolSchema::decode(schemas[name].clone())?;
            let expected = ToolSchema::decode(expected)?;
            assert_eq!(actual, expected, "{name} input schema");
        }
        Ok(())
    })
}

#[test]
fn the_six_read_list_get_tools_are_byte_identical_to_their_rest_endpoints_same_fixture_input()
-> Result<(), BoxError> {
    surface_test(McpHarnessOptions::default(), async |client| {
        let id = client.harness.seed_page_id.value();
        // Seed the proposal before either adapter reads it so no write can change the comparison.
        let proposal = client
            .call(
                "propose_change",
                propose_args(&id, &client.harness.seed_base_hash, None),
            )
            .await?;
        let proposal: Value = serde_json::from_str(text(&proposal))?;
        let proposal_id = proposal["id"].as_str().expect("seeded proposal id");

        for (tool, args, path) in [
            (
                "search",
                json!({"q": "Doc"}),
                "/api/v1/search?q=Doc".to_owned(),
            ),
            (
                "read_page",
                json!({"id": id}),
                format!("/api/v1/pages/{id}"),
            ),
            (
                "get_page_metadata",
                json!({"id": id}),
                format!("/api/v1/pages/{id}/metadata"),
            ),
            (
                "validate_links",
                json!({"id": id}),
                format!("/api/v1/pages/{id}/validate-links"),
            ),
            ("list_changes", json!({}), "/api/v1/changes".to_owned()),
            (
                "get_change",
                json!({"id": proposal_id}),
                format!("/api/v1/changes/{proposal_id}"),
            ),
        ] {
            let result = client.call(tool, args).await?;
            let rest = client.rest_get(&path).await?;
            assert_eq!(text(&result), rest, "{tool} versus {path}");
        }
        Ok(())
    })
}

#[test]
fn propose_change_is_structural_parity_with_post_api_v1_changes_all_fields_except_the_freshly_minted_id()
-> Result<(), BoxError> {
    fn decode(body: &str) -> Result<ProposeChangeResponse, BoxError> {
        let mut fields: BTreeMap<String, String> = serde_json::from_str(body)?;
        let mut required = |name| {
            fields
                .remove(name)
                .ok_or_else(|| io::Error::other(format!("Missing proposal field: {name}")))
        };
        let response = ProposeChangeResponse {
            id: required("id")?,
            status: required("status")?,
            unified_diff: required("unified_diff")?,
        };
        if let Some((name, _)) = fields.first_key_value() {
            return Err(io::Error::other(format!("Unknown proposal field: {name}")).into());
        }
        Ok(response)
    }

    surface_test(McpHarnessOptions::default(), async |client| {
        let id = client.harness.seed_page_id.value();
        let base_hash = &client.harness.seed_base_hash;
        let result = client
            .call("propose_change", propose_args(&id, base_hash, None))
            .await?;
        let rest = client
            .rest_post(&propose_request(&id, base_hash, None))
            .await?;
        let mcp = decode(text(&result))?;
        let rest = decode(&rest)?;

        // Each insert mints its own ID. Both adapters compute the diff from the same base and content.
        assert_ne!(mcp.id, rest.id);
        assert!(CANONICAL_PROPOSAL_ID.matches(&mcp.id));
        assert_eq!(mcp.status, rest.status);
        assert_eq!(mcp.unified_diff, rest.unified_diff);
        Ok(())
    })
}

#[test]
fn proposed_content_round_trips_as_utf_8_bytes_no_base64_multi_byte_content_stores_verbatim()
-> Result<(), BoxError> {
    const CONTENT: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/mcp/surface-utf8-edit.md"
    ));
    surface_test(McpHarnessOptions::default(), async |client| {
        let harness = client.harness;
        let args = propose_args(
            &harness.seed_page_id.value(),
            &harness.seed_base_hash,
            Some(CONTENT),
        );
        let result = client.call("propose_change", args).await?;
        assert!(!is_err(&result), "{result}");
        // Compare the stored bytes directly so a lossy decoder cannot hide a change.
        assert_eq!(harness.proposal_content_bytes()?, CONTENT.as_bytes());
        Ok(())
    })
}

#[test]
fn page_tools_reject_missing_non_string_and_non_canonical_ids_with_the_frozen_invalid_page_id_envelope()
-> Result<(), BoxError> {
    surface_test(McpHarnessOptions::default(), async |client| {
        let fixture = raw_cases()?;
        let cases = fixture["malformed_ids"]
            .as_array()
            .expect("malformed id cases");
        assert_eq!(cases.len(), 3);
        for tool in ["read_page", "get_page_metadata", "validate_links"] {
            for args in cases {
                let result = client.call(tool, args.clone()).await?;
                assert!(is_err(&result), "{tool} {args}: {result}");
                assert!(
                    text(&result).contains("invalid_page_id"),
                    "{tool} {args}: {result}"
                );
            }
        }
        Ok(())
    })
}

#[test]
fn get_change_distinguishes_malformed_ids_from_well_formed_unknown_ids() -> Result<(), BoxError> {
    surface_test(McpHarnessOptions::default(), async |client| {
        let fixture = raw_cases()?;
        let malformed_ids = fixture["malformed_ids"]
            .as_array()
            .expect("malformed id cases");
        assert_eq!(malformed_ids.len(), 3);
        for args in malformed_ids {
            let result = client.call("get_change", args.clone()).await?;
            assert!(is_err(&result), "{args}: {result}");
            assert!(
                text(&result).contains("invalid_propose_request"),
                "{args}: {result}"
            );
        }

        let unknown = client
            .call("get_change", fixture["unknown_proposal"].clone())
            .await?;
        assert!(is_err(&unknown), "{unknown}");
        assert!(text(&unknown).contains("not_found"), "{unknown}");
        Ok(())
    })
}

#[test]
fn propose_change_maps_malformed_argument_shapes_and_stale_bases_to_stable_client_errors()
-> Result<(), BoxError> {
    surface_test(McpHarnessOptions::default(), async |client| {
        let harness = client.harness;
        let fixture = raw_cases()?;
        let malformed_operations = fixture["malformed_operations"]
            .as_array()
            .expect("malformed operation cases");
        assert_eq!(malformed_operations.len(), 3);
        for args in malformed_operations {
            let result = client.call("propose_change", args.clone()).await?;
            assert!(is_err(&result), "{args}: {result}");
            assert!(
                text(&result).contains("invalid_propose_request"),
                "{args}: {result}"
            );
        }

        let stale_hash = format!("sha256:{}", "0".repeat(64));
        let stale = client
            .call(
                "propose_change",
                propose_args(&harness.seed_page_id.value(), &stale_hash, None),
            )
            .await?;
        assert!(is_err(&stale), "{stale}");
        assert!(text(&stale).contains("stale_base"), "{stale}");
        Ok(())
    })
}

#[test]
fn propose_parser_precedence_stays_identical_through_real_rest_and_mcp_adapters()
-> Result<(), BoxError> {
    surface_test(McpHarnessOptions::default(), async |client| {
        let fixture = raw_cases()?;
        let cases = fixture["parser_precedence"]
            .as_array()
            .expect("parser precedence cases");
        assert_eq!(cases.len(), 2);
        for case in cases {
            let rest_json = case["request"].as_str().expect("REST request JSON");
            let expected = case["expected"].as_str().expect("exact refusal text");
            let mcp = client
                .call("propose_change", serde_json::from_str(rest_json)?)
                .await?;
            let rest = client.rest_post(rest_json).await?;
            assert!(is_err(&mcp), "{mcp}");
            assert_eq!(text(&mcp), expected);
            assert_eq!(rest, expected);
        }
        Ok(())
    })
}

#[test]
fn excluded_create_proposals_keep_the_invalid_request_code_with_an_accurate_rest_and_mcp_message()
-> Result<(), BoxError> {
    let policy = ContentPathPolicy::create(|path| path.value() == "doc.md", |_| true, |_| true);
    surface_test(
        McpHarnessOptions {
            primary_policy: Arc::new(policy),
            ..McpHarnessOptions::default()
        },
        async |client| {
            let fixture = raw_cases()?;
            let case = &fixture["excluded_create"];
            let rest_json = case["request"].as_str().expect("REST request JSON");
            let expected = case["expected"].as_str().expect("exact refusal text");
            let mcp = client
                .call("propose_change", serde_json::from_str(rest_json)?)
                .await?;
            let rest = client.rest_post(rest_json).await?;
            assert!(is_err(&mcp), "{mcp}");
            assert_eq!(text(&mcp), expected);
            assert_eq!(rest, expected);
            assert!(client.harness.proposal_rows()?.is_empty());
            Ok(())
        },
    )
}

#[test]
fn dns_rebinding_an_sse_get_with_an_origin_outside_the_allowlist_does_not_succeed()
-> Result<(), BoxError> {
    mcp_test(McpHarnessOptions::default(), mcp_module, async |harness| {
        let response = harness
            .raw_mcp_get(
                Some(&harness.propose_bearer),
                Some("http://evil.example.com"),
            )
            .await?;
        assert!(!response.status.is_success());
        Ok(())
    })
}

#[cfg(test)]
mod rust_only {
    use super::*;
    use http::StatusCode;
    use plainbase_http::mcp::MCP_PATH;

    #[test]
    fn disallowed_origin_returns_403_with_the_origin_refusal_message() -> Result<(), BoxError> {
        surface_test(McpHarnessOptions::default(), async |client| {
            let request = Request::get(MCP_PATH)
                .header(header::HOST, "127.0.0.1")
                .header(header::CONNECTION, "close")
                .header(
                    header::AUTHORIZATION,
                    format!("Bearer {}", client.harness.propose_bearer),
                )
                .header(header::ORIGIN, "http://evil.example.com")
                .body(Body::empty())?;
            let response = client.request(request).await?;
            assert_eq!(response.status, StatusCode::FORBIDDEN);
            assert!(
                response
                    .body
                    .contains("Invalid Origin host: evil.example.com")
            );
            Ok(())
        })
    }

    #[test]
    fn tool_schema_defaults_match_explicit_nulls_and_object_type() -> Result<(), BoxError> {
        let omitted = ToolSchema::decode(json!({}))?;
        let explicit = ToolSchema::decode(
            json!({"$schema": null, "properties": null, "required": null, "$defs": null, "type": "object"}),
        )?;
        assert_eq!(omitted, explicit);
        Ok(())
    }
}
