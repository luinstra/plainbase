//! Port of server/src/test/kotlin/com/plainbase/frameworks/ktor/RestGoldenTest.kt.
//!
//! The demo pages are the frozen inputs. Seed their IDs before rebuilding the real index and
//! recompute the hashes from disk so the snapshots pin the wire contract independently.

use std::collections::HashSet;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::LazyLock;

use axum::{Router, body::Body, response::Response};
use http::{HeaderValue, Method, Request, StatusCode, header};
use indexmap::IndexMap;
use plainbase_domain::{
    content::TreePath,
    kt,
    page::PageId,
    repository::Supersession,
    root::{RootName, RootedPath},
};
use plainbase_protocol::{JsonText, JsonTree};
use regex::Regex;
use tower::ServiceExt;

use crate::support::golden::RestGolden;
use crate::support::liveness::{REQUEST_DEADLINE, request_watchdog, runtime};
use crate::support::rest::{BoxError, RestHarness, TestRouteOptions};
use crate::support::rest_module::rest_module_client;
use crate::support::rest_multiroot::finish_rest_fixture;

#[path = "../support/read_assertions.rs"]
pub mod read_assertions;

use read_assertions::body_as_text;

const DEMO_DOCS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../fixtures/demo-docs");
const DEPLOY_GUIDE_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const WELCOME_ID: &str = "0197b1c0-5e2a-7b34-9c1d-2f6a8e4b7d01";
const SEEDED_PAGES: [(&str, &str); 2] = [
    ("guides/deploy-guide.md", DEPLOY_GUIDE_ID),
    ("index.md", WELCOME_ID),
];

macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/rest-golden/",
            $name
        ))
    };
}

const DEPLOY_GUIDE: &str = fixture!("page-deploy-guide.json");
const WELCOME: &str = fixture!("page-index.json");
const DEPLOY_GUIDE_HTML: &str = fixture!("page-html-deploy-guide.json");
const TREE: &str = fixture!("tree.json");
const TREE_ORDER: &str = fixture!("tree-order.txt");

// The root part recognizes the segment without trying to duplicate the root-name validator.
static URI_GRAMMAR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\Aplainbase://[a-z0-9][a-z0-9-]*/[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}",
        r"(#[^@]+)?@([0-9a-f]{7,40}|sha256:[0-9a-f]{64})\z",
    ))
    .expect("fixed citation URI grammar")
});

#[derive(Debug)]
struct DemoHashes {
    deploy_guide: String,
    welcome: String,
}

fn golden_test(
    block: impl AsyncFnOnce(Router, DemoHashes) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let demo = Path::new(DEMO_DOCS);
    let hashes = DemoHashes {
        deploy_guide: RestGolden::content_hash_of(&demo.join(SEEDED_PAGES[0].0))?,
        welcome: RestGolden::content_hash_of(&demo.join(SEEDED_PAGES[1].0))?,
    };
    let (harness, parts) = RestHarness::new(
        demo,
        |id_map| {
            for (path, id) in SEEDED_PAGES {
                let path = RootedPath {
                    root: RootName::PRIMARY,
                    path: TreePath::require(path)?,
                };
                id_map.bind(&path, PageId::require(id)?, false, &Supersession::none())?;
            }
            Ok(())
        },
        TestRouteOptions::default(),
    )?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let client = rest_module_client(parts)?;
        runtime().block_on(block(client, hashes))
    }));
    finish_rest_fixture(outcome, [harness.close()])
}

pub async fn request(client: &Router, method: Method, path: &str) -> Result<Response, BoxError> {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .body(Body::empty())?;
    Ok(request_watchdog(client.clone().oneshot(request), REQUEST_DEADLINE).await??)
}

pub async fn response_json(mut response: Response) -> Result<JsonTree, BoxError> {
    // A response without a media type still decodes with the client's UTF-8 default.
    response
        .headers_mut()
        .entry(header::CONTENT_TYPE)
        .or_insert(HeaderValue::from_static("application/json"));
    Ok(JsonTree::parse(&body_as_text(response).await?)?)
}

async fn json_body(response: Response) -> Result<JsonTree, BoxError> {
    assert_eq!(response.status(), StatusCode::OK);
    let body = response_json(response).await?;
    object(&body)?;
    Ok(body)
}

pub fn object(value: &JsonTree) -> Result<&IndexMap<JsonText, JsonTree>, BoxError> {
    match value {
        JsonTree::Object(fields) => Ok(fields),
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, "expected a JSON object").into()),
    }
}

pub fn array(value: &JsonTree) -> Result<&[JsonTree], BoxError> {
    match value {
        JsonTree::Array(items) => Ok(items),
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, "expected a JSON array").into()),
    }
}

pub fn field<'a>(value: &'a JsonTree, name: &str) -> Result<&'a JsonTree, BoxError> {
    object(value)?.get(&JsonText::from(name)).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("missing JSON field {name}"),
        )
        .into()
    })
}

pub fn primitive_content(value: &JsonTree) -> Result<String, BoxError> {
    match value {
        JsonTree::String(text) | JsonTree::Literal(text) => Ok(text.to_utf8()?),
        JsonTree::Null => Ok("null".to_owned()),
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, "expected a JSON primitive").into()),
    }
}

// Substitute within decoded string values, including the hash embedded in a citation URI.
pub fn golden_with_hash(source: &str, hash: &str) -> Result<JsonTree, BoxError> {
    fn substitute(value: &mut JsonTree, hash: &str) -> Result<(), BoxError> {
        match value {
            JsonTree::Object(fields) => {
                for field in fields.values_mut() {
                    substitute(field, hash)?;
                }
            }
            JsonTree::Array(items) => {
                for item in items {
                    substitute(item, hash)?;
                }
            }
            JsonTree::String(text) => {
                let value = text.to_utf8()?;
                if value.contains("{{content_hash}}") {
                    *text = JsonText::from(value.replace("{{content_hash}}", hash).as_str());
                }
            }
            JsonTree::Null | JsonTree::Literal(_) => {}
        }
        Ok(())
    }

    let mut value = JsonTree::parse(source)?;
    substitute(&mut value, hash)?;
    Ok(value)
}

#[test]
fn get_api_v1_pages_id_matches_the_frozen_golden_deploy_guide() -> Result<(), BoxError> {
    golden_test(async |client, hashes| {
        let body = json_body(
            request(
                &client,
                Method::GET,
                &format!("/api/v1/pages/{DEPLOY_GUIDE_ID}"),
            )
            .await?,
        )
        .await?;
        assert_eq!(body, golden_with_hash(DEPLOY_GUIDE, &hashes.deploy_guide)?);
        // Keep the independent hash and explicit nullable fields pinned alongside the snapshot.
        assert_eq!(
            primitive_content(field(&body, "content_hash")?)?,
            hashes.deploy_guide
        );
        assert_eq!(field(&body, "commit")?, &JsonTree::Null);
        let citation = field(&body, "citation")?;
        assert_eq!(field(citation, "commit")?, &JsonTree::Null);
        assert_eq!(field(citation, "heading_id")?, &JsonTree::Null);
        assert!(URI_GRAMMAR.is_match(&primitive_content(field(citation, "uri")?)?));
        Ok(())
    })
}

#[test]
fn get_api_v1_pages_id_matches_the_frozen_golden_index_md() -> Result<(), BoxError> {
    golden_test(async |client, hashes| {
        let body =
            json_body(request(&client, Method::GET, &format!("/api/v1/pages/{WELCOME_ID}")).await?)
                .await?;
        assert_eq!(body, golden_with_hash(WELCOME, &hashes.welcome)?);
        Ok(())
    })
}

#[test]
fn an_uppercase_id_path_parameter_resolves_to_the_same_page_the_response_carries_lowercase()
-> Result<(), BoxError> {
    golden_test(async |client, hashes| {
        let uppercase = DEPLOY_GUIDE_ID.to_ascii_uppercase();
        let body =
            json_body(request(&client, Method::GET, &format!("/api/v1/pages/{uppercase}")).await?)
                .await?;
        assert_eq!(body, golden_with_hash(DEPLOY_GUIDE, &hashes.deploy_guide)?);
        assert_eq!(primitive_content(field(&body, "id")?)?, DEPLOY_GUIDE_ID);
        Ok(())
    })
}

#[test]
fn get_api_v1_pages_by_path_path_returns_the_identical_shape_and_values_as_by_id()
-> Result<(), BoxError> {
    golden_test(async |client, hashes| {
        let by_path = json_body(
            request(
                &client,
                Method::GET,
                "/api/v1/pages/by-path/docs/guides/deploy-guide",
            )
            .await?,
        )
        .await?;
        let by_id = json_body(
            request(
                &client,
                Method::GET,
                &format!("/api/v1/pages/{DEPLOY_GUIDE_ID}"),
            )
            .await?,
        )
        .await?;
        assert_eq!(by_path, by_id);
        assert_eq!(
            by_path,
            golden_with_hash(DEPLOY_GUIDE, &hashes.deploy_guide)?
        );
        Ok(())
    })
}

#[test]
fn get_api_v1_pages_id_html_matches_the_frozen_golden_html_markup_itself_is_non_frozen()
-> Result<(), BoxError> {
    golden_test(async |client, hashes| {
        let mut body = json_body(
            request(
                &client,
                Method::GET,
                &format!("/api/v1/pages/{DEPLOY_GUIDE_ID}/html"),
            )
            .await?,
        )
        .await?;
        // Pin rendered anchors, rooted links and source markers while allowing markup to evolve.
        let html = primitive_content(field(&body, "html")?)?;
        assert!(!kt::is_blank(&html));
        for fragment in [
            r#"id="deploy-guide""#,
            r#"id="prerequisites""#,
            r#"href="/docs/infra/kubernetes""#,
            r#"src="/assets/docs/infra/assets/diagram.svg""#,
        ] {
            assert!(html.contains(fragment), "missing {fragment} in {html}");
        }
        assert!(Regex::new(r#"data-pb-src="[0-9]+-[0-9]+""#)?.is_match(&html));
        if let JsonTree::Object(fields) = &mut body {
            fields.insert(
                JsonText::from("html"),
                JsonTree::String(JsonText::from("{{html}}")),
            );
        }
        assert_eq!(
            body,
            golden_with_hash(DEPLOY_GUIDE_HTML, &hashes.deploy_guide)?
        );
        Ok(())
    })
}

#[test]
fn get_api_v1_tree_matches_the_shape_scoped_golden_m4_types_membership_field_values_incl_url()
-> Result<(), BoxError> {
    golden_test(async |client, _| {
        let body = json_body(request(&client, Method::GET, "/api/v1/tree").await?).await?;
        let seeded_ids = HashSet::from([DEPLOY_GUIDE_ID.to_owned(), WELCOME_ID.to_owned()]);
        let actual = RestGolden::normalize_tree(body, &seeded_ids)?;
        let expected = RestGolden::normalize_tree(JsonTree::parse(TREE)?, &seeded_ids)?;
        assert_eq!(actual, expected);
        Ok(())
    })
}

#[test]
fn tree_child_ordering_matches_the_documented_not_frozen_collation_updatable_with_review()
-> Result<(), BoxError> {
    fn walk(node: &JsonTree, out: &mut Vec<String>) -> Result<(), BoxError> {
        let kind = primitive_content(field(node, "type")?)?;
        let path = primitive_content(field(node, "path")?)?;
        out.push(format!("{kind}:{path}"));
        if kind == "folder" {
            for child in array(field(node, "children")?)? {
                walk(child, out)?;
            }
        }
        Ok(())
    }

    golden_test(async |client, _| {
        let body = json_body(request(&client, Method::GET, "/api/v1/tree").await?).await?;
        let mut served = Vec::new();
        for root in array(field(&body, "roots")?)? {
            walk(field(root, "tree")?, &mut served)?;
        }
        let expected: Vec<_> = kt::lines(TREE_ORDER)
            .filter(|line| !kt::is_blank(line) && !line.starts_with('#'))
            .collect();
        assert_eq!(served, expected);
        Ok(())
    })
}

#[test]
fn error_envelopes_match_the_frozen_goldens_a4_codes_regex_decides_400_vs_404_never_jdk_leniency()
-> Result<(), BoxError> {
    golden_test(async |client, _| {
        let cases = [
            // The short UUID fails canonical shape even though the JDK accepted it.
            (
                "/api/v1/pages/1-1-1-1-1",
                StatusCode::BAD_REQUEST,
                fixture!("error-invalid-page-id.json"),
            ),
            // IDs are opaque: an unknown shape-valid v4 ID is a miss.
            (
                "/api/v1/pages/a3bb189e-8bf9-4888-9912-ace4e6543002",
                StatusCode::NOT_FOUND,
                fixture!("error-page-not-found.json"),
            ),
            (
                "/api/v1/pages/by-path/docs/no/such/page",
                StatusCode::NOT_FOUND,
                fixture!("error-by-path-not-found.json"),
            ),
            // Asset paths are decoded once before the tree-path check.
            (
                "/assets/%2e%2e/secrets",
                StatusCode::BAD_REQUEST,
                fixture!("error-invalid-path.json"),
            ),
        ];
        assert_eq!(cases.len(), 4);
        for (path, status, expected) in cases {
            let response = request(&client, Method::GET, path).await?;
            assert_eq!(response.status(), status, "{path}");
            assert_eq!(
                response_json(response).await?,
                JsonTree::parse(expected)?,
                "{path}"
            );
        }
        Ok(())
    })
}
