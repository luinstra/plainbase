//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/FrontmatterIdWireTest.kt`.
//!
//! Agents can trust `frontmatter.id` only when the indexer accepts the in-file claim. The
//! Markdown still exposes the verbatim frontmatter, including a refused claim.

use std::error::Error;

use axum::body::{Body, to_bytes};
use axum::http::Request;
use axum::response::Response;
use indexmap::IndexMap;
use plainbase_domain::kt;
use plainbase_http::routes::{page_routes, with_page_route_matching};
use plainbase_protocol::{JsonText, JsonTree};
use plainbase_testkit::{with_temp_tree, write_page};
use tower::ServiceExt;

use rest::{TestRouteOptions, rest_test};

#[path = "support/rest.rs"]
pub mod rest;

pub const CLAIMED_ID: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/frontmatter-id-wire/claimed-id.txt"
));
const OWNER: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/frontmatter-id-wire/owner.md"
));
const THIEF: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/frontmatter-id-wire/b-thief.md"
));

async fn json_body(response: Response) -> Result<JsonTree, Box<dyn Error + Send + Sync>> {
    let body = to_bytes(response.into_body(), usize::MAX).await?;
    Ok(JsonTree::parse(&kt::decode_to_string(&body))?)
}

fn json_object(value: &JsonTree) -> &IndexMap<JsonText, JsonTree> {
    let JsonTree::Object(fields) = value else {
        panic!("expected JSON object, found {value:?}");
    };
    fields
}

fn required<'a>(value: &'a JsonTree, key: &str) -> &'a JsonTree {
    json_object(value)
        .get(&JsonText::from(key))
        .unwrap_or_else(|| panic!("missing JSON field '{key}'"))
}

fn primitive_content(value: &JsonTree) -> String {
    match value {
        JsonTree::String(text) | JsonTree::Literal(text) => String::from_utf16_lossy(&text.0),
        JsonTree::Null => "null".to_owned(),
        _ => panic!("expected JSON primitive, found {value:?}"),
    }
}

fn primitive_boolean(value: &JsonTree) -> bool {
    match kt::uppercase(&primitive_content(value)).as_str() {
        "TRUE" => true,
        "FALSE" => false,
        _ => panic!("expected boolean content, found {value:?}"),
    }
}

#[test]
fn a_materialized_in_file_id_is_present_in_frontmatter_and_equals_the_top_level_id()
-> Result<(), Box<dyn Error + Send + Sync>> {
    with_temp_tree(
        |root| Ok(write_page(root, "owner.md", OWNER)?),
        |root| {
            rest_test(
                root,
                |_| Ok(()),
                TestRouteOptions::default(),
                |parts| with_page_route_matching(page_routes().with_state(parts.seal())),
                async |client, _| {
                    let response = client
                        .oneshot(
                            Request::get("/api/v1/pages/by-path/docs/owner").body(Body::empty())?,
                        )
                        .await?;
                    let body = json_body(response).await?;
                    assert!(primitive_boolean(required(&body, "id_materialized")));
                    assert_eq!(primitive_content(required(&body, "id")), CLAIMED_ID);
                    let frontmatter = required(&body, "frontmatter");
                    assert_eq!(primitive_content(required(frontmatter, "id")), CLAIMED_ID);
                    Ok(())
                },
            )
        },
    )
}

#[test]
fn a_rejected_in_file_id_duplicate_claim_is_omitted_from_frontmatter_the_top_level_id_is_the_resolved_one()
-> Result<(), Box<dyn Error + Send + Sync>> {
    with_temp_tree(
        |root| {
            // Path order gives the first claim to a-owner.md, so b-thief.md gets a fresh ID.
            write_page(root, "a-owner.md", OWNER)?;
            Ok(write_page(root, "b-thief.md", THIEF)?)
        },
        |root| {
            rest_test(
                root,
                |_| Ok(()),
                TestRouteOptions::default(),
                |parts| with_page_route_matching(page_routes().with_state(parts.seal())),
                async |client, _| {
                    let response = client
                        .clone()
                        .oneshot(
                            Request::get("/api/v1/pages/by-path/docs/b-thief")
                                .body(Body::empty())?,
                        )
                        .await?;
                    let thief = json_body(response).await?;
                    assert!(!primitive_boolean(required(&thief, "id_materialized")));
                    assert_ne!(primitive_content(required(&thief, "id")), CLAIMED_ID);
                    assert!(
                        !json_object(required(&thief, "frontmatter"))
                            .contains_key(&JsonText::from("id"))
                    );
                    // The rejected claim still appears verbatim in the source shown to agents.
                    assert!(
                        primitive_content(required(&thief, "markdown"))
                            .contains(&format!("id: {CLAIMED_ID}"))
                    );

                    let response = client
                        .oneshot(
                            Request::get("/api/v1/pages/by-path/docs/a-owner")
                                .body(Body::empty())?,
                        )
                        .await?;
                    let owner = json_body(response).await?;
                    assert_eq!(primitive_content(required(&owner, "id")), CLAIMED_ID);
                    let frontmatter = required(&owner, "frontmatter");
                    assert_eq!(primitive_content(required(frontmatter, "id")), CLAIMED_ID);
                    Ok(())
                },
            )
        },
    )
}
