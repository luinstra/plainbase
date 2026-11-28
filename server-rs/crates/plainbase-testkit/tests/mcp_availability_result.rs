//! Port of `server/src/test/kotlin/com/plainbase/frameworks/mcp/McpAvailabilityResultTest.kt`.
//! Agents keep their citations when a page is temporarily unreadable.

pub mod support;

use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use axum::Router;
use serde_json::{Value, json};

use support::mcp::{
    McpHarness, McpHarnessOptions, mcp_http1_request, mcp_module, mcp_router_test,
    serve_mcp_connection,
};
use support::mcp_result::{is_err, text};
use support::rest::BoxError;

async fn call(
    router: Router,
    harness: &McpHarness,
    bearer: &str,
    tool: &str,
    arguments: Value,
) -> Result<Value, BoxError> {
    let request = harness.tool_request(bearer, tool, arguments)?;
    let (client, server) = tokio::io::duplex(4096);
    let serve = async {
        serve_mcp_connection(router, IpAddr::V4(Ipv4Addr::LOCALHOST), server)
            .await
            .map_err(BoxError::from)
    };
    let (response, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::try_join!(mcp_http1_request(client, request), serve)
    })
    .await??;
    response.rpc_result(1)
}

#[test]
fn read_page_reports_root_unavailable_and_tells_the_agent_to_keep_citations_when_the_root_is_down()
-> Result<(), BoxError> {
    mcp_router_test(
        McpHarnessOptions::default(),
        mcp_module,
        async |router, harness| {
            harness.mark_main_unavailable();

            let result = call(
                router,
                harness,
                &harness.read_only_bearer,
                "read_page",
                json!({"id": harness.seed_page_id.value()}),
            )
            .await?;

            assert!(is_err(&result), "{result}");
            let message = text(&result);
            assert!(message.contains("root_unavailable"), "{message}");
            assert!(message.contains("keep your citations"), "{message}");
            Ok(())
        },
    )
}

#[test]
fn read_page_reports_absence_unverified_when_a_live_binding_is_temporarily_missing_from_the_snapshot()
-> Result<(), BoxError> {
    mcp_router_test(
        McpHarnessOptions::default(),
        mcp_module,
        async |router, harness| {
            harness.move_seed_page_to_limbo()?;

            let result = call(
                router,
                harness,
                &harness.read_only_bearer,
                "read_page",
                json!({"id": harness.seed_page_id.value()}),
            )
            .await?;

            assert!(is_err(&result), "{result}");
            let message = text(&result);
            assert!(message.contains("absence_unverified"), "{message}");
            assert!(message.contains("KEEP your citations"), "{message}");
            assert!(message.contains("do not re-create it"), "{message}");
            Ok(())
        },
    )
}

#[test]
fn propose_change_maps_a_root_outage_inside_the_outer_mcp_error_boundary() -> Result<(), BoxError> {
    mcp_router_test(
        McpHarnessOptions::default(),
        mcp_module,
        async |router, harness| {
            harness.mark_main_unavailable();
            let proposed_content = include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/mcp/availability-edit.md"
            ));

            let result = call(
                router,
                harness,
                &harness.propose_bearer,
                "propose_change",
                json!({
                    "operation": "edit",
                    "page_id": harness.seed_page_id.value(),
                    "root": "docs",
                    "base_hash": harness.seed_base_hash,
                    "proposed_content": proposed_content,
                    "rationale": "availability contract",
                }),
            )
            .await?;

            assert!(is_err(&result), "{result}");
            let message = text(&result);
            assert!(message.contains("root_unavailable"), "{message}");
            assert!(message.contains("Nothing was written"), "{message}");
            Ok(())
        },
    )
}
