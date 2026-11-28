//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/SearchRouteShapeContract.kt`.
//!
//! Every enabled engine runs the same wire-shape assertions through its own server wiring.
//! The embedded engine's exact values are covered by its goldens.

use std::{fmt, path::Path};

use axum::{
    Router,
    body::{Body, to_bytes},
};
use http::{Request, StatusCode};
use plainbase_testkit::{with_temp_tree, write_page};
use tower::ServiceExt;

#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;
use read_assertions::{RawObject, primitive_int, primitive_long};
use support::rest::BoxError;

/// Boots one engine over the supplied content root and runs requests through its HTTP client.
pub trait ServeSearchRoute {
    fn serve<T>(
        &self,
        root: &Path,
        block: impl AsyncFnOnce(Router) -> Result<T, BoxError>,
    ) -> Result<T, BoxError>;
}

pub struct SearchRouteShapeContract<S> {
    serve: S,
}

impl<S> fmt::Debug for SearchRouteShapeContract<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SearchRouteShapeContract")
            .finish_non_exhaustive()
    }
}

impl<S: ServeSearchRoute> SearchRouteShapeContract<S> {
    pub fn new(serve: S) -> Self {
        Self { serve }
    }

    pub fn with_corpus<T>(
        &self,
        block: impl AsyncFnOnce(Router) -> Result<T, BoxError>,
    ) -> Result<T, BoxError> {
        // Plain ASCII matching terms keep tokenization out of the shape assertions. The two hits
        // cover the heading and page levels, and the slug collision produces one null URL.
        let pages = [
            (
                "a/zebra.md",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/search-route-shape/zebra.md"
                )),
            ),
            (
                "a/zulu.md",
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/search-route-shape/zulu.md"
                )),
            ),
        ];
        assert_eq!(pages.len(), 2);
        with_temp_tree(
            |root| {
                for (path, source) in pages {
                    write_page(root, path, source)?;
                }
                Ok(())
            },
            |root| self.serve.serve(root, block),
        )
    }

    pub fn assert_hit_response(&self) -> Result<(), BoxError> {
        self.with_corpus(async |client| {
            let body = search(&client, "quagga").await?;
            assert_top_level_shape(&body, "quagga");
            assert!(
                primitive_long(&body["total"]).is_some(),
                "total must decode as a long"
            );

            let hits: Vec<RawObject> = serde_json::from_str(body["hits"].get())?;
            // Both matching pages must appear for the checks to cover both hit levels and the collision.
            let mut paths: Vec<_> = hits.iter().map(|hit| string(hit, "path")).collect();
            paths.sort_unstable();
            assert_eq!(paths, ["a/zebra.md", "a/zulu.md"]);

            for hit in &hits {
                assert_hit_shape(hit);
            }
            assert_eq!(
                hits.iter().filter(|hit| hit["url"].get() == "null").count(),
                1
            );
            assert_eq!(
                hits.iter()
                    .filter(|hit| hit["heading_id"].get() == "null")
                    .count(),
                1
            );
            Ok(())
        })
    }

    pub fn assert_zero_hit_response(&self) -> Result<(), BoxError> {
        self.with_corpus(async |client| {
            let body = search(&client, "xyzzyplugh").await?;
            assert_top_level_shape(&body, "xyzzyplugh");
            assert_eq!(primitive_long(&body["total"]), Some(0));
            assert!(
                serde_json::from_str::<Vec<Box<serde_json::value::RawValue>>>(body["hits"].get())?
                    .is_empty()
            );
            Ok(())
        })
    }

    pub fn assert_invalid_query_response(&self) -> Result<(), BoxError> {
        self.with_corpus(async |client| {
            let body = search_body(&client, "", StatusCode::BAD_REQUEST).await?;
            let error: RawObject = serde_json::from_str(body["error"].get())?;
            // The shared code is stable across engines. The embedded engine's golden pins the message.
            assert_eq!(string(&error, "code"), "invalid_query");
            string(&error, "message");
            Ok(())
        })
    }
}

pub async fn search(client: &Router, query: &str) -> Result<RawObject, BoxError> {
    search_body(client, query, StatusCode::OK).await
}

async fn search_body(
    client: &Router,
    query: &str,
    expected_status: StatusCode,
) -> Result<RawObject, BoxError> {
    let response = client
        .clone()
        .oneshot(Request::get(format!("/api/v1/search?q={query}")).body(Body::empty())?)
        .await?;
    assert_eq!(response.status(), expected_status);
    Ok(serde_json::from_slice(
        &to_bytes(response.into_body(), usize::MAX).await?,
    )?)
}

pub fn assert_top_level_shape(body: &RawObject, expected_query: &str) {
    assert_eq!(string(body, "query"), expected_query);
    string(body, "engine");
    int(body, "limit");
    int(body, "offset");
    assert!(
        body["hits"].get().starts_with('['),
        "hits must be a JSON array"
    );
}

pub fn assert_hit_shape(hit: &RawObject) {
    string(hit, "page_id");
    string(hit, "path");
    nullable_string(hit, "url");
    string(hit, "title");
    let heading_id = nullable_string(hit, "heading_id");
    let heading_text = nullable_string(hit, "heading_text");
    assert_eq!(
        heading_text.is_none(),
        heading_id.is_none(),
        "hit shape: {hit:?}"
    );
    let heading_path: Vec<String> =
        serde_json::from_str(hit["heading_path"].get()).expect("heading_path string array");
    if heading_id.is_none() {
        assert!(heading_path.is_empty(), "hit shape: {hit:?}");
    }

    let snippet_length = string(hit, "snippet").encode_utf16().count();
    let ranges: Vec<RawObject> =
        serde_json::from_str(hit["highlights"].get()).expect("highlights array");
    for range in ranges {
        let start = int(&range, "start");
        let end = int(&range, "end");
        assert!(
            0 <= start && start < end && usize::try_from(end).unwrap() <= snippet_length,
            "hit shape: {hit:?}"
        );
    }
    assert!(
        hit["score"]
            .get()
            .parse::<f64>()
            .expect("score must be a JSON number")
            .is_finite(),
        "hit shape: {hit:?}"
    );

    let citation: RawObject = serde_json::from_str(hit["citation"].get()).expect("citation object");
    string(&citation, "page_id");
    assert_eq!(
        nullable_string(&citation, "heading_id"),
        heading_id,
        "hit shape: {hit:?}"
    );
    string(&citation, "path");
    string(&citation, "content_hash");
    assert_eq!(citation["commit"].get(), "null", "hit shape: {hit:?}");
    string(&citation, "uri");
}

pub fn string(object: &RawObject, key: &str) -> String {
    serde_json::from_str(object[key].get())
        .unwrap_or_else(|_| panic!("{key} must be a JSON string in {object:?}"))
}

fn nullable_string(object: &RawObject, key: &str) -> Option<String> {
    serde_json::from_str(object[key].get())
        .unwrap_or_else(|_| panic!("{key} must be a JSON string or null in {object:?}"))
}

fn int(object: &RawObject, key: &str) -> i32 {
    let value = &object[key];
    assert!(
        !value.get().starts_with('"'),
        "{key} must be a JSON integer in {object:?}"
    );
    primitive_int(value).unwrap_or_else(|| panic!("{key} must be a JSON integer in {object:?}"))
}

mod fts5_search_route_shape {
    use super::{BoxError, Path, Router, SearchRouteShapeContract, ServeSearchRoute};
    use crate::support::{
        rest::{TestRouteOptions, rest_test},
        rest_module::rest_module_client,
    };

    #[derive(Debug)]
    struct Fts5;

    impl ServeSearchRoute for Fts5 {
        fn serve<T>(
            &self,
            root: &Path,
            block: impl AsyncFnOnce(Router) -> Result<T, BoxError>,
        ) -> Result<T, BoxError> {
            rest_test(
                root,
                |_| Ok(()),
                TestRouteOptions::default(),
                rest_module_client,
                async |client, _| block(client).await,
            )
        }
    }

    #[test]
    fn a_hit_response_carries_every_frozen_a2_field_with_its_frozen_type_nullables_present_null()
    -> Result<(), BoxError> {
        SearchRouteShapeContract::new(Fts5).assert_hit_response()
    }

    #[test]
    fn a_zero_hit_response_keeps_the_identical_top_level_shape_with_an_empty_hits_array()
    -> Result<(), BoxError> {
        SearchRouteShapeContract::new(Fts5).assert_zero_hit_response()
    }

    #[test]
    fn an_a1_violation_answers_the_frozen_error_envelope_shape_with_the_cross_engine_code()
    -> Result<(), BoxError> {
        SearchRouteShapeContract::new(Fts5).assert_invalid_query_response()
    }
}
