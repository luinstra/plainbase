//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/SearchInvariantTest.kt`.
//!
//! Every enabled engine owes these wire invariants. The citation, title, and URL agree with
//! other reads over the same published index.

use std::{collections::HashMap, path::Path};

use axum::{
    Router,
    body::{Body, to_bytes},
    response::Response,
};
use http::{Request, StatusCode};
use plainbase_testkit::{with_temp_tree, write_page};
use serde_json::value::RawValue;
use serde_json::{Map, Value};
use tower::ServiceExt;

#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;
use read_assertions::{RawObject, primitive_content, primitive_int, raw_primitive_content};
use support::rest::{BoxError, TestRouteOptions, rest_test};
use support::rest_module::rest_module_client;

const DEMO_DOCS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../fixtures/demo-docs");
const ROCKETS: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/search-invariant/rockets.md"
));

async fn get(client: &Router, target: &str) -> Result<Response, BoxError> {
    Ok(client
        .clone()
        .oneshot(Request::get(target).body(Body::empty())?)
        .await?)
}

async fn json_object(response: Response) -> Result<Map<String, Value>, BoxError> {
    Ok(serde_json::from_slice(
        &to_bytes(response.into_body(), usize::MAX).await?,
    )?)
}

async fn search_hits(client: &Router, q: &str) -> Result<Vec<Map<String, Value>>, BoxError> {
    Ok(serde_json::from_str(
        raw_search_hits(client, q).await?.get(),
    )?)
}

async fn raw_search_hits(client: &Router, q: &str) -> Result<Box<RawValue>, BoxError> {
    let response = get(client, &format!("/api/v1/search?q={q}")).await?;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    let mut body: RawObject = serde_json::from_slice(&bytes)?;
    Ok(body.remove("hits").expect("hits field"))
}

fn invariant_test(
    root: &Path,
    test: impl AsyncFnOnce(Router) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    rest_test(
        root,
        |_| Ok(()),
        TestRouteOptions::default(),
        rest_module_client,
        async |client, _| test(client).await,
    )
}

#[test]
fn scores_are_finite_and_non_increasing_in_hit_order_a4() -> Result<(), BoxError> {
    invariant_test(Path::new(DEMO_DOCS), async |client| {
        let hits = search_hits(&client, "deploy").await?;
        assert!(!hits.is_empty());
        let scores: Vec<_> = hits
            .iter()
            .map(|hit| hit["score"].as_f64().expect("score must be a JSON number"))
            .collect();
        assert!(scores.iter().all(|score| score.is_finite()));
        assert!(scores.windows(2).all(|pair| pair[0] >= pair[1]));
        Ok(())
    })
}

// A UTF-16 offset may only fall before or after both halves of a surrogate pair.
fn is_code_point_boundary(units: &[u16], offset: usize) -> bool {
    offset == 0
        || offset == units.len()
        || !((0xd800..=0xdbff).contains(&units[offset - 1])
            && (0xdc00..=0xdfff).contains(&units[offset]))
}

#[test]
fn highlight_offsets_are_well_formed_per_a3_incl_the_surrogate_boundary_rule_non_bmp_fixture()
-> Result<(), BoxError> {
    let pages = [("rockets.md", ROCKETS)];
    assert_eq!(pages.len(), 1);
    with_temp_tree(
        |root| {
            for (path, source) in pages {
                write_page(root, path, source)?;
            }
            Ok(())
        },
        |root| {
            invariant_test(root, async |client| {
                // Matched tokens flank supplementary characters, distinguishing UTF-16 from byte offsets.
                let hits: Vec<RawObject> =
                    serde_json::from_str(raw_search_hits(&client, "launch").await?.get())?;
                assert!(!hits.is_empty());
                for hit in hits {
                    let units: Vec<_> = raw_primitive_content(&hit["snippet"])
                        .encode_utf16()
                        .collect();
                    let highlights: Vec<RawObject> = serde_json::from_str(hit["highlights"].get())?;
                    let ranges: Vec<_> = highlights
                        .iter()
                        .map(|range| {
                            (
                                usize::try_from(
                                    primitive_int(&range["start"]).expect("integer start"),
                                )
                                .unwrap(),
                                usize::try_from(primitive_int(&range["end"]).expect("integer end"))
                                    .unwrap(),
                            )
                        })
                        .collect();
                    for &(start, end) in &ranges {
                        let len = units.len();
                        assert!(
                            start < end && end <= len,
                            "range [{start}, {end}) in snippet of length {len}"
                        );
                        assert!(
                            is_code_point_boundary(&units, start),
                            "start {start} splits a pair"
                        );
                        assert!(
                            is_code_point_boundary(&units, end),
                            "end {end} splits a pair"
                        );
                    }
                    assert!(ranges.windows(2).all(|pair| pair[0].1 <= pair[1].0));
                }
                Ok(())
            })
        },
    )
}

#[test]
fn citation_coherence_a_search_citation_verifies_against_the_concurrent_get_pages_id_b7()
-> Result<(), BoxError> {
    invariant_test(Path::new(DEMO_DOCS), async |client| {
        let hits = search_hits(&client, "deploy").await?;
        assert!(!hits.is_empty());
        for hit in hits {
            let citation = hit["citation"].as_object().expect("citation object");
            let page_id = primitive_content(&citation["page_id"]);
            let page =
                json_object(get(&client, &format!("/api/v1/pages/{page_id}")).await?).await?;
            assert_eq!(citation["content_hash"], page["content_hash"]);
            assert_eq!(citation["path"], page["path"]);
        }
        Ok(())
    })
}

#[test]
fn url_and_title_agree_with_the_tree_endpoint_b7_snapshot_fields_never_engine_copies()
-> Result<(), BoxError> {
    fn walk<'a>(
        node: &'a Value,
        by_id: &mut HashMap<std::borrow::Cow<'a, str>, &'a Map<String, Value>>,
    ) {
        let node = node.as_object().expect("tree node");
        if primitive_content(&node["type"]) == "page" {
            by_id.insert(primitive_content(&node["id"]), node);
        } else {
            for child in node["children"].as_array().expect("tree children") {
                walk(child, by_id);
            }
        }
    }

    invariant_test(Path::new(DEMO_DOCS), async |client| {
        let tree = json_object(get(&client, "/api/v1/tree").await?).await?;
        let mut by_id = HashMap::new();
        for root in tree["roots"].as_array().expect("tree roots") {
            walk(&root.as_object().expect("tree root")["tree"], &mut by_id);
        }
        let hits = search_hits(&client, "deploy").await?;
        assert!(!hits.is_empty());
        for hit in hits {
            let node = by_id[&primitive_content(&hit["page_id"])];
            assert_eq!(&hit["url"], node.get("url").unwrap_or(&Value::Null));
            assert_eq!(hit["title"], node["title"]);
        }
        Ok(())
    })
}
