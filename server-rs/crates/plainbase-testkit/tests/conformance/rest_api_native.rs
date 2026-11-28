//! Port of server/src/nativeTest/kotlin/com/plainbase/frameworks/ktor/RestApiNativeTest.kt.
//!
//! The compiled REST module exercises the page and tree serializers and the frontmatter date
//! parser on real index data. Using a single router request exposes the original redirect.

use http::{Method, StatusCode, header};
use plainbase_protocol::{JsonText, JsonTree};

use crate::rest_golden::{array, field, object, primitive_content, request, response_json};
use crate::support::liveness::runtime;
use crate::support::rest::{BoxError, NativeRestOptions, with_rest_services};
use crate::support::rest_module::rest_module_client;

const PAGE_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const PAGE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/rest-api-native/native.md"
));
const STALE: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/rest-api-native/stale.md"
));

#[test]
fn rest_surface_serves_page_json_tree_error_envelope_and_permalink_natively() -> Result<(), BoxError>
{
    let pages = [("guides/native.md", PAGE), ("guides/stale.md", STALE)];
    assert_eq!(pages.len(), 2);
    with_rest_services(
        NativeRestOptions {
            pages: pages.into_iter().collect(),
            ..NativeRestOptions::default()
        },
        |parts| {
            let client = rest_module_client(parts)?;
            runtime().block_on(async {
                let uppercase = PAGE_ID.to_ascii_uppercase();
                let response =
                    request(&client, Method::GET, &format!("/api/v1/pages/{uppercase}")).await?;
                assert_eq!(response.status(), StatusCode::OK);
                let body = response_json(response).await?;
                assert_eq!(primitive_content(field(&body, "id")?)?, PAGE_ID);
                assert_eq!(
                    primitive_content(field(&body, "url")?)?,
                    "/docs/guides/native"
                );
                let citation = field(&body, "citation")?;
                assert_eq!(primitive_content(field(citation, "page_id")?)?, PAGE_ID);

                let body =
                    response_json(request(&client, Method::GET, "/api/v1/tree").await?).await?;
                let [entry] = array(field(&body, "roots")?)? else {
                    return Err("expected a single root entry".into());
                };
                assert_eq!(primitive_content(field(entry, "root")?)?, "docs");
                let tree = field(entry, "tree")?;
                assert_eq!(primitive_content(field(tree, "type")?)?, "folder");
                let guides = array(field(tree, "children")?)?
                    .first()
                    .ok_or("missing first folder child")?;
                assert_eq!(primitive_content(field(guides, "url")?)?, "/docs/guides");

                // An impossible calendar date must be present as null after parsing and encoding.
                let mut by_title = indexmap::IndexMap::new();
                for page in array(field(guides, "children")?)? {
                    let fields = object(page)?;
                    if fields
                        .get(&JsonText::from("type"))
                        .map(primitive_content)
                        .transpose()?
                        .as_deref()
                        == Some("page")
                    {
                        let title = fields
                            .get(&JsonText::from("title"))
                            .map(primitive_content)
                            .transpose()?;
                        by_title.insert(title, page);
                    }
                }
                let native = by_title
                    .get(&Some("Native Page".to_owned()))
                    .ok_or("missing Native Page")?;
                assert_eq!(primitive_content(field(native, "updated")?)?, "2026-05-30");
                let stale = by_title
                    .get(&Some("Stale".to_owned()))
                    .ok_or("missing Stale")?;
                assert_eq!(field(stale, "updated")?, &JsonTree::Null);

                let invalid = request(&client, Method::GET, "/api/v1/pages/1-1-1-1-1").await?;
                assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
                let body = response_json(invalid).await?;
                assert_eq!(
                    primitive_content(field(field(&body, "error")?, "code")?)?,
                    "invalid_page_id"
                );

                // The bare permalink survives rebuilding the index through the admin route.
                let path = format!("/p/{PAGE_ID}");
                let permalink = request(&client, Method::GET, &path).await?;
                assert_eq!(permalink.status(), StatusCode::FOUND);
                assert_eq!(
                    permalink.headers().get(header::LOCATION),
                    Some(&http::HeaderValue::from_static("/docs/guides/native"))
                );
                assert_eq!(
                    request(&client, Method::POST, "/api/v1/admin/rescan")
                        .await?
                        .status(),
                    StatusCode::OK
                );
                let permalink = request(&client, Method::GET, &path).await?;
                assert_eq!(
                    permalink.headers().get(header::LOCATION),
                    Some(&http::HeaderValue::from_static("/docs/guides/native"))
                );
                Ok(())
            })
        },
    )
}
