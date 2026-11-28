//! Port of `server/src/test/kotlin/com/plainbase/frameworks/mcp/McpFacadeIdentityTest.kt`.

pub mod support;

use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr};
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::{Router, body::Body};
use http::{Request, StatusCode, header, request::Parts};
use plainbase_domain::principal::Agent;
use plainbase_http::mcp::{MCP_PATH, PlainbaseMcpServer, build_plainbase_mcp_server};
use plainbase_http::routes::EmbeddedFrontend;
use plainbase_http::{Admitted, RouteState, Services, plainbase_module_with_mcp};
use rmcp::ServerHandler;
use rmcp::model::{CallToolRequestParams, CallToolResponse, ErrorData};
use rmcp::service::{RequestContext, RoleServer};
use serde_json::{Value, json};

use support::mcp::{
    McpHarness, McpHarnessOptions, McpResponse, mcp_http1_request, mcp_router_test,
    serve_mcp_connection,
};
use support::mcp_result::{is_err, text};
use support::rest::BoxError;

const UNAUTHORIZED_BODY: &str =
    r#"{"error":{"code":"unauthorized","message":"Authentication required"}}"#;
const EMPTY_PROPOSALS: &str = r#"{"proposals":[]}"#;
const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

#[derive(Default)]
struct Observation {
    factory_invocations: AtomicUsize,
    token_id: Mutex<Option<String>>,
}

struct RecordingHandler {
    inner: PlainbaseMcpServer,
    mounted: RouteState,
    composed: RouteState,
    observation: Arc<Observation>,
}

impl ServerHandler for RecordingHandler {
    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let parts = context
            .extensions
            .get::<Parts>()
            .expect("HTTP request parts");
        let agent = parts.extensions.get::<Agent>().expect("the admitted agent");
        let admitted = parts.extensions.get::<Admitted>().expect("HTTP admission");
        *self.observation.token_id.lock().unwrap() = Some(agent.token_id.clone());

        let mounted = self.mounted.inputs();
        let composed = self.composed.inputs();
        assert_eq!(
            mounted.roots().collect::<HashSet<_>>(),
            composed.roots().collect::<HashSet<_>>()
        );
        assert_eq!(
            mounted.transport.max_write_body_bytes,
            composed.transport.max_write_body_bytes
        );
        // Keep both assemblies alive and compare addresses while borrowing each facade inside its hop.
        let expected = self
            .composed
            .blocking()
            .run(admitted, facade_addresses)
            .await
            .unwrap();
        let actual = self
            .mounted
            .blocking()
            .run(admitted, facade_addresses)
            .await
            .unwrap();
        assert_eq!(actual.0, expected.0, "guarded read facade");
        assert_eq!(actual.1, expected.1, "guarded proposal facade");
        assert_eq!(actual.2, expected.2, "discussion transport facade");

        self.inner.call_tool(request, context).await
    }
}

fn facade_addresses(services: &Services) -> (usize, usize, Option<usize>) {
    (
        ptr::from_ref(services.read()).cast::<()>().addr(),
        ptr::from_ref(services.proposals()).cast::<()>().addr(),
        services
            .discussions()
            .map(|facade| ptr::from_ref(facade).cast::<()>().addr()),
    )
}

fn identity_test(
    test: impl AsyncFnOnce(&Router, &McpHarness, &Observation) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let observation = Arc::new(Observation::default());
    mcp_router_test(
        McpHarnessOptions::default(),
        |parts, cancellation| {
            let composed = parts.with_discussions(None).seal();
            let expected = composed.clone();
            let observation = observation.clone();
            Ok(plainbase_module_with_mcp(
                composed,
                EmbeddedFrontend::embedded(),
                None,
                cancellation,
                move |mounted| {
                    observation
                        .factory_invocations
                        .fetch_add(1, Ordering::SeqCst);
                    RecordingHandler {
                        inner: build_plainbase_mcp_server(mounted.clone()),
                        mounted,
                        composed: expected.clone(),
                        observation: observation.clone(),
                    }
                },
            )?)
        },
        async |router, harness| test(&router, harness, &observation).await,
    )
}

async fn request(router: &Router, request: Request<Body>) -> Result<McpResponse, BoxError> {
    let (client, server) = tokio::io::duplex(4096);
    let serve = async {
        serve_mcp_connection(router.clone(), LOOPBACK, server)
            .await
            .map_err(BoxError::from)
    };
    let (response, ()) = tokio::time::timeout(Duration::from_secs(15), async {
        tokio::try_join!(mcp_http1_request(client, request), serve)
    })
    .await??;
    Ok(response)
}

async fn call(
    router: &Router,
    harness: &McpHarness,
    name: &str,
    args: Value,
) -> Result<Value, BoxError> {
    let call = harness.tool_request(&harness.propose_bearer, name, args)?;
    request(router, call).await?.rpc_result(1)
}

#[test]
fn should_reject_an_unauthenticated_sse_connection_before_factory_construction()
-> Result<(), BoxError> {
    identity_test(async |router, _, observation| {
        let raw_get = Request::get(MCP_PATH)
            .header(header::HOST, "127.0.0.1")
            .header(header::CONNECTION, "close")
            .body(Body::empty())?;
        let response = request(router, raw_get).await?;
        assert_eq!(response.status, StatusCode::UNAUTHORIZED);
        assert_eq!(response.body, UNAUTHORIZED_BODY);
        assert_eq!(observation.factory_invocations.load(Ordering::SeqCst), 0);
        Ok(())
    })
}

#[test]
fn should_pass_the_captured_agent_and_existing_guarded_facades_through_the_real_sse_mount()
-> Result<(), BoxError> {
    identity_test(async |router, harness, observation| {
        let result = call(router, harness, "list_changes", json!({})).await?;
        assert_eq!(observation.factory_invocations.load(Ordering::SeqCst), 1);
        assert_eq!(
            observation.token_id.lock().unwrap().as_deref(),
            Some(harness.propose_token_id.as_str())
        );
        assert!(!is_err(&result), "{result}");
        assert_eq!(text(&result), EMPTY_PROPOSALS);
        Ok(())
    })
}

#[test]
fn should_contain_a_missing_test_only_discussion_facade_and_keep_the_sse_session_open()
-> Result<(), BoxError> {
    identity_test(async |router, harness, observation| {
        let missing = call(router, harness, "list_discussions", json!({"root": "docs"})).await?;
        assert_eq!(
            observation.token_id.lock().unwrap().take().as_deref(),
            Some(harness.propose_token_id.as_str())
        );
        assert!(is_err(&missing), "{missing}");
        assert_eq!(
            text(&missing),
            r#"{"error":{"code":"internal","message":"Internal error"}}"#
        );

        let next = call(router, harness, "list_changes", json!({})).await?;
        assert_eq!(
            observation.token_id.lock().unwrap().take().as_deref(),
            Some(harness.propose_token_id.as_str())
        );
        assert!(!is_err(&next), "{next}");
        assert_eq!(text(&next), EMPTY_PROPOSALS);
        Ok(())
    })
}
