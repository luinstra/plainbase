//! Port of `server/src/nativeTest/kotlin/com/plainbase/frameworks/ktor/AgentDirectCommitNativeTest.kt`.
//!
//! The native route smoke covers bearer extraction, the persisted agent mode lookup and the
//! in-glob direct PUT in one request sequence.

use std::net::{IpAddr, Ipv4Addr};
use std::sync::Arc;

use axum::{Extension, body::Body};
use http::{Request, StatusCode, header};
use indexmap::IndexMap;
use plainbase_domain::repository::AgentMode;
use plainbase_domain::root::RootName;
use plainbase_domain::service::CommitGlob;
use plainbase_http::routes::EmbeddedFrontend;
use plainbase_http::{HttpAdmission, READ_TIMEOUT, plainbase_module};
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

pub mod support;
use support::rest::{BoxError, NativeRestOptions, with_rest_services};

const PAGE_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const MARKDOWN: &str = "text/markdown";
const ORIGINAL: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/agent-direct-commit-native/native.md"
));
const EDIT_SUFFIX: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/agent-direct-commit-native/edit-suffix.txt"
));

#[test]
fn an_in_glob_agent_commit_direct_commits_natively() -> Result<(), BoxError> {
    with_rest_services(
        NativeRestOptions {
            pages: IndexMap::from([("docs/native.md", ORIGINAL)]),
            agent_direct_commit_globs: vec![CommitGlob::parse("docs/**", RootName::PRIMARY)?],
            ..NativeRestOptions::default()
        },
        |parts| {
            let state = parts.seal();
            let admission = Arc::new(HttpAdmission::new());
            assert!(admission.arm()?);
            let client = plainbase_module(
                state.clone(),
                EmbeddedFrontend::embedded(),
                None,
                CancellationToken::new(),
            )?
            .into_router(admission.clone(), READ_TIMEOUT)
            .layer(Extension(IpAddr::V4(Ipv4Addr::LOCALHOST)));
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?
                .block_on(async {
                    // Mint into the same repository that the real bearer extractor reads.
                    let admitted = admission.try_admit().map_err(|refusal| refusal.message())?;
                    let token = state
                        .blocking()
                        .run(&admitted, |services| {
                            services.tokens().mint("ci", AgentMode::Commit, None)
                        })
                        .await??;
                    drop(admitted);

                    let bearer = format!("Bearer {}", token.plaintext);
                    let uri = format!("/api/v1/pages/{PAGE_ID}");
                    let get = Request::get(&uri)
                        .header(header::AUTHORIZATION, &bearer)
                        .body(Body::empty())?;
                    let response = client.clone().oneshot(get).await?;
                    let tag = response
                        .headers()
                        .get(header::ETAG)
                        .ok_or("page ETag missing")?;
                    let put = Request::put(&uri)
                        .header(header::AUTHORIZATION, bearer)
                        .header(header::IF_MATCH, tag)
                        .header(header::CONTENT_TYPE, MARKDOWN)
                        .body(Body::from(format!("{ORIGINAL}{EDIT_SUFFIX}")))?;
                    assert_eq!(client.oneshot(put).await?.status(), StatusCode::OK);
                    Ok(())
                })
        },
    )
}
