//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/RootedMissHintTest.kt`.
//!
//! A rooted tombstone stays gone even when another registered root holds the same page ID.

use std::fs;
use std::sync::Arc;

use axum::response::Response;
use http::{HeaderValue, Method, StatusCode, header};
use plainbase_domain::{
    content::TreePath,
    page::PageId,
    root::{HistoryMode, RootName},
    service::PageRootResolver,
};

use super::rest_golden::{read_assertions::body_as_text, request};
use super::root_pin_rest::with_liveness_roots;
use crate::support::ambiguous_id_map::RetiredElsewhereIdMap;
use crate::support::liveness::{REQUEST_DEADLINE, request_watchdog};
use crate::support::rest::BoxError;
use crate::support::rest_multiroot::{IndexFixtureFactory, MultiRootRestOptions, test_root};

const ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";

fn resolver_for(
    id: PageId,
    live_roots: Vec<RootName>,
) -> Result<IndexFixtureFactory<PageRootResolver>, BoxError> {
    let notes = RootName::require("notes")?;
    let gone = TreePath::require("gone.md")?;
    Ok(Box::new(move |index| {
        Arc::new(PageRootResolver::new(
            Arc::new(RetiredElsewhereIdMap::new(
                index.id_map.clone(),
                id,
                notes,
                gone,
                live_roots,
            )),
            index.root_registry.clone(),
            index.policies.clone(),
        ))
    }))
}

fn rooted_miss(
    names: &[&str],
    live_roots: Vec<RootName>,
    check: impl AsyncFnOnce(Response) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let parent = tempfile::Builder::new()
        .prefix("pb-rooted-miss")
        .tempdir()?;
    let mut roots = Vec::with_capacity(names.len());
    for name in names {
        let path = parent.path().join(format!("{name}-root"));
        fs::create_dir(&path)?;
        roots.push(test_root(name, &path, true, HistoryMode::Off)?);
    }
    let id = PageId::require(ID)?;
    with_liveness_roots(
        roots,
        MultiRootRestOptions {
            resolver_factory: Some(resolver_for(id, live_roots)?),
            ..MultiRootRestOptions::default()
        },
        |parts, _| Ok(parts),
        async |client, _| {
            // The in-process request leaves redirects untouched.
            check(request(&client, Method::GET, &format!("/p/notes/{id}")).await?).await
        },
    )
}

async fn body_text(mut response: Response) -> Result<String, BoxError> {
    response
        .headers_mut()
        .entry(header::CONTENT_TYPE)
        .or_insert(HeaderValue::from_static("text/plain"));
    request_watchdog(body_as_text(response), REQUEST_DEADLINE).await?
}

#[test]
fn a_rooted_miss_returns_one_alternate_link_for_its_live_holder() -> Result<(), BoxError> {
    rooted_miss(
        &["docs", "notes"],
        vec![RootName::PRIMARY],
        async |response| {
            assert_eq!(response.status(), StatusCode::GONE);
            let links: Vec<_> = response.headers().get_all(header::LINK).iter().collect();
            assert_eq!(links, [&format!("</p/docs/{ID}>; rel=\"alternate\"")]);
            assert_eq!(
                response
                    .headers()
                    .get(header::CACHE_CONTROL)
                    .map(header::HeaderValue::to_str)
                    .transpose()?,
                Some("no-store")
            );
            let body = body_text(response).await?;
            assert!(body.contains("notes"), "{body}");
            assert!(body.contains("gone.md"), "{body}");
            assert!(!body.contains("/p/docs"), "{body}");
            Ok(())
        },
    )
}

#[test]
fn a_rooted_miss_returns_rank_ordered_alternate_links_for_every_live_holder() -> Result<(), BoxError>
{
    rooted_miss(
        &["docs", "notes", "other"],
        vec![RootName::PRIMARY, RootName::require("other")?],
        async |response| {
            assert_eq!(response.status(), StatusCode::GONE);
            let links: Vec<_> = response.headers().get_all(header::LINK).iter().collect();
            assert_eq!(
                links,
                [
                    &format!("</p/docs/{ID}>; rel=\"alternate\""),
                    &format!("</p/other/{ID}>; rel=\"alternate\""),
                ]
            );
            assert_eq!(
                response
                    .headers()
                    .get(header::CACHE_CONTROL)
                    .map(header::HeaderValue::to_str)
                    .transpose()?,
                Some("no-store")
            );
            let body = body_text(response).await?;
            assert!(body.contains("notes"), "{body}");
            assert!(!body.contains("/p/docs"), "{body}");
            assert!(!body.contains("/p/other"), "{body}");
            Ok(())
        },
    )
}

#[test]
fn a_hintless_rooted_miss_has_no_link_header_and_remains_uncacheable() -> Result<(), BoxError> {
    rooted_miss(&["docs", "notes"], vec![], async |response| {
        assert_eq!(response.status(), StatusCode::GONE);
        assert!(response.headers().get(header::LINK).is_none());
        assert_eq!(
            response
                .headers()
                .get(header::CACHE_CONTROL)
                .map(header::HeaderValue::to_str)
                .transpose()?,
            Some("no-store")
        );
        Ok(())
    })
}
