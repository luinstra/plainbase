//! Port of `server/src/test/kotlin/com/plainbase/frameworks/mcp/McpRootPinTest.kt`.
//!
//! MCP authenticates each request before tool dispatch. Root names are public and reads
//! make no write audit, so an unregistered or malformed read pin returns `invalid_root`.
//! A pin to a registered root that holds the ID succeeds. REST defers the requested
//! root's registration until after the read check and answers `page_not_found`.
//! Edit proposal pins check syntax on input. The edit gate runs before the client gets
//! the durable resolution outcome.

pub mod support;

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;
use std::time::Duration;

use axum::{Router, body::Body};
use http::{Request, StatusCode, header};
use plainbase_domain::{content::ContentPathPolicy, root::RootName};
use serde_json::{Value, json};

use support::mcp::{
    McpHarness, McpHarnessOptions, McpResponse, mcp_http1_request, mcp_module, mcp_router_test,
    serve_mcp_connection,
};
use support::mcp_result::{is_err, text};
use support::rest::BoxError;

struct Client<'a> {
    router: Router,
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
        let (response, ()) = tokio::time::timeout(Duration::from_secs(15), async {
            tokio::try_join!(mcp_http1_request(client, request), serve)
        })
        .await??;
        Ok(response)
    }

    async fn call(&self, tool: &str, arguments: Value) -> Result<Value, BoxError> {
        let request = self.harness.tool_request(self.bearer, tool, arguments)?;
        self.request(request).await?.rpc_result(1)
    }

    async fn get(&self, path: &str) -> Result<McpResponse, BoxError> {
        let request = Request::get(path)
            .header(header::HOST, "127.0.0.1")
            .header(header::CONNECTION, "close")
            .header(header::AUTHORIZATION, format!("Bearer {}", self.bearer))
            .body(Body::empty())?;
        self.request(request).await
    }

    async fn read_page(&self, root: Option<&str>) -> Result<Value, BoxError> {
        let mut arguments = json!({"id": self.harness.seed_page_id.value()});
        if let Some(root) = root {
            arguments["root"] = json!(root);
        }
        self.call("read_page", arguments).await
    }

    async fn propose_edit(&self, root: &str) -> Result<Value, BoxError> {
        self.call(
            "propose_change",
            json!({
                "operation": "edit",
                "page_id": self.harness.seed_page_id.value(),
                "base_hash": self.harness.seed_base_hash,
                "proposed_content": include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/mcp/surface-edit.md"
                )),
                "rationale": "r",
                "root": root,
            }),
        )
        .await
    }
}

fn root_pin_test(
    options: McpHarnessOptions,
    test: impl AsyncFnOnce(Client<'_>) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    mcp_router_test(options, mcp_module, async |router, harness| {
        test(Client {
            router,
            harness,
            bearer: &harness.read_only_bearer,
        })
        .await
    })
}

#[test]
fn a_policy_hidden_page_uses_ordinary_not_found_vocabulary_over_mcp_and_rest()
-> Result<(), BoxError> {
    let hidden = ContentPathPolicy::create(|path| path.value() != "doc.md", |_| true, |_| true);
    root_pin_test(
        McpHarnessOptions {
            primary_policy: Arc::new(hidden),
            ..McpHarnessOptions::default()
        },
        async |client| {
            for root in [None, Some("docs")] {
                let result = client.read_page(root).await?;
                assert!(is_err(&result), "{result}");
                let message = text(&result);
                assert!(message.contains("not_found"), "{message}");
                assert!(!message.contains("absence_unverified"), "{message}");
            }

            let id = client.harness.seed_page_id.value();
            for path in [
                format!("/api/v1/pages/{id}"),
                format!("/api/v1/pages/{id}?root=docs"),
                format!("/p/{id}"),
                format!("/p/docs/{id}"),
            ] {
                let response = client.get(&path).await?;
                assert_eq!(response.status, StatusCode::NOT_FOUND, "{path}");
                assert!(
                    response.body.contains("page_not_found"),
                    "{}",
                    response.body
                );
                assert!(
                    !response.body.contains("absence_unverified"),
                    "{}",
                    response.body
                );
            }
            Ok(())
        },
    )
}

#[test]
fn read_page_root_docs_registered_holds_it_succeeds_root_ghost_a_b_invalid_root()
-> Result<(), BoxError> {
    root_pin_test(McpHarnessOptions::default(), async |client| {
        let result = client.read_page(Some("docs")).await?;
        assert!(!is_err(&result), "{result}");

        for root in ["ghost", "a/b"] {
            let result = client.read_page(Some(root)).await?;
            assert!(is_err(&result), "{result}");
            let message = text(&result);
            assert!(message.contains("invalid_root"), "{root}: {message}");
        }
        Ok(())
    })
}

#[test]
fn get_page_metadata_validate_links_honor_the_same_root_pin_root_ghost_invalid_root()
-> Result<(), BoxError> {
    root_pin_test(McpHarnessOptions::default(), async |client| {
        let id = client.harness.seed_page_id.value();
        for tool in ["get_page_metadata", "validate_links"] {
            let result = client
                .call(tool, json!({"id": id, "root": "ghost"}))
                .await?;
            let message = text(&result);
            assert!(message.contains("invalid_root"), "{tool}: {message}");
        }
        Ok(())
    })
}

fn assert_ambiguity(result: &Value, id: &str) -> Result<Value, BoxError> {
    assert!(is_err(result), "{result}");
    // isError carries failure separately. Agents retry by root, so the flat body keeps the page ID.
    let body: Value = serde_json::from_str(text(result))?;
    assert_eq!(body["code"], "ambiguous_page_id");
    assert_eq!(body["id"], id);
    let candidates = body["candidates"].as_array().expect("candidate array");
    let roots: Vec<_> = candidates
        .iter()
        .map(|candidate| &candidate["root"])
        .collect();
    assert_eq!(roots, [&json!("docs"), &json!("notes")]);
    Ok(body)
}

#[test]
fn a_fake_ambiguous_bare_read_answers_the_ambiguous_page_id_body_with_one_candidate_per_holding_root()
-> Result<(), BoxError> {
    root_pin_test(
        McpHarnessOptions {
            ambiguous_roots: vec![RootName::PRIMARY, RootName::require("notes")?],
            ..McpHarnessOptions::default()
        },
        async |client| {
            let result = client.read_page(None).await?;
            let body = assert_ambiguity(&result, &client.harness.seed_page_id.value())?;
            let message = body["message"].as_str().expect("ambiguity message");
            assert!(message.contains("root"), "{message}");

            // A root pin is the prescribed retry for an ambiguous bare read.
            let result = client.read_page(Some("docs")).await?;
            assert!(!is_err(&result), "{result}");
            Ok(())
        },
    )
}

#[test]
fn a_bare_read_with_a_live_claimant_and_a_foreign_tombstone_ambiguous_page_id_with_the_status_neutral_retired_note_no_410()
-> Result<(), BoxError> {
    root_pin_test(
        McpHarnessOptions {
            ambiguous_roots: vec![RootName::PRIMARY],
            retired_roots: vec![RootName::require("notes")?],
            ..McpHarnessOptions::default()
        },
        async |client| {
            let result = client.read_page(None).await?;
            // Retry candidates include the retired claimant in registry order.
            let body = assert_ambiguity(&result, &client.harness.seed_page_id.value())?;
            let message = body["message"].as_str().expect("ambiguity message");
            // The same note works for the REST 404 and stale_base edit outcomes.
            assert!(
                message.contains("some candidate roots have retired this id"),
                "{message}"
            );
            assert!(!message.contains("410"), "{message}");
            let keys: BTreeSet<_> = body
                .as_object()
                .expect("ambiguity body")
                .keys()
                .map(String::as_str)
                .collect();
            assert_eq!(
                keys,
                BTreeSet::from(["code", "id", "candidates", "message"])
            );
            Ok(())
        },
    )
}

#[test]
fn propose_change_edit_pin_root_docs_holds_it_proceeds_root_ghost_non_owner_is_stale_base_never_a_re_resolve()
-> Result<(), BoxError> {
    root_pin_test(McpHarnessOptions::default(), async |mut client| {
        client.bearer = &client.harness.propose_bearer;
        let result = client.propose_edit("docs").await?;
        assert!(!is_err(&result), "{result}");

        // A legal but unregistered pin goes to the guarded edit and cannot fall back to docs.
        let result = client.propose_edit("ghost").await?;
        let message = text(&result);
        assert!(message.contains("stale_base"), "{message}");

        let result = client.propose_edit("a/b").await?;
        let message = text(&result);
        assert!(message.contains("invalid_root"), "{message}");
        Ok(())
    })
}

#[test]
fn propose_change_edit_pin_a_read_only_agent_is_denied_before_the_pin_is_durable_validated()
-> Result<(), BoxError> {
    root_pin_test(McpHarnessOptions::default(), async |client| {
        // The valid pin holds the page. The edit gate must still answer with an authorization refusal.
        let result = client.propose_edit("docs").await?;
        assert!(is_err(&result), "{result}");
        let message = text(&result);
        assert!(message.contains("forbidden"), "{message}");
        Ok(())
    })
}

#[test]
fn rest_contrast_root_ghost_read_is_404_page_not_found_deferred_while_mcp_root_ghost_is_invalid_root()
-> Result<(), BoxError> {
    root_pin_test(McpHarnessOptions::default(), async |client| {
        let result = client.read_page(Some("ghost")).await?;
        let message = text(&result);
        assert!(message.contains("invalid_root"), "{message}");

        let id = client.harness.seed_page_id.value();
        let response = client
            .get(&format!("/api/v1/pages/{id}?root=ghost"))
            .await?;
        assert_eq!(response.status, StatusCode::NOT_FOUND);
        assert!(
            response.body.contains("page_not_found"),
            "{}",
            response.body
        );
        Ok(())
    })
}
