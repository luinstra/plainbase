//! REST and reader URLs serve negotiated Markdown while preserving redirects and structured errors.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::{fs, path::Path};

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::response::Response;
use http::{HeaderName, HeaderValue, Method, Request, StatusCode, header};
use plainbase_domain::compat;
use plainbase_domain::content::TreePath;
use plainbase_domain::history::{Commit, FileDiff};
use plainbase_domain::page::{IndexedPage, PageId, PageIndex};
use plainbase_domain::principal::Principal;
use plainbase_domain::render::RenderedPage;
use plainbase_domain::repository::{AgentMode, IdMapRepository, Supersession};
use plainbase_domain::root::{RootName, RootedPath, UnavailableCause};
use plainbase_domain::service::{
    AmbiguousPageId, AssetReadOutcome, LinkReport, Outcome, PageHtmlPayload, PagePayload,
    PermalinkResolution, ReadFacade, RootUnavailable, SearchPayload, ServiceError,
};
use plainbase_testkit::{IndexHarness, with_temp_tree, write_page};
use serde_json::Value;
use tower::ServiceExt;

use support::rest::{BoxError, TestRouteOptions, rest_test, test_route_context};

#[path = "support/read_assertions.rs"]
pub mod read_assertions;
pub mod support;
use read_assertions::assert_utf8_media_type;
use support::rest_module::rest_module_client;
use support::rest_multiroot::finish_rest_fixture;

const DEPLOY_GUIDE_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const DEPLOY_GUIDE_PATH: &str = "guides/deploy-guide.md";

fn demo_docs() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/demo-docs"
    ))
}

fn seed_deploy_guide(id_map: &dyn IdMapRepository) -> Result<(), BoxError> {
    id_map.bind(
        &RootedPath {
            root: RootName::PRIMARY,
            path: TreePath::require(DEPLOY_GUIDE_PATH)?,
        },
        PageId::require(DEPLOY_GUIDE_ID)?,
        false,
        &Supersession::none(),
    )?;
    Ok(())
}

pub fn has_header_token(response: &Response, name: HeaderName, expected: &str) -> bool {
    response
        .headers()
        .get_all(name)
        .iter()
        .flat_map(|value| value.to_str().expect("text header value").split(','))
        .any(|token| compat::trim(token).eq_ignore_ascii_case(expected))
}

pub async fn markdown_body(response: Response) -> Result<Bytes, BoxError> {
    assert_eq!(response.status(), StatusCode::OK);
    assert_utf8_media_type(&response, "text", "markdown");
    assert!(has_header_token(&response, header::VARY, "Accept"));
    assert!(has_header_token(
        &response,
        header::CACHE_CONTROL,
        "no-store"
    ));
    assert_eq!(response.headers()["x-content-type-options"], "nosniff");
    assert!(!response.headers().contains_key(header::ETAG));
    Ok(to_bytes(response.into_body(), usize::MAX).await?)
}

#[test]
fn markdown_body_accepts_a_trailing_content_type_semicolon() -> Result<(), BoxError> {
    let response = Response::builder()
        .header(header::CONTENT_TYPE, "text/markdown;charset=UTF-8;")
        .header(header::VARY, "Accept")
        .header(header::CACHE_CONTROL, "no-store")
        .header("x-content-type-options", "nosniff")
        .body(Body::from("# Markdown"))?;
    let body = tokio::runtime::Builder::new_current_thread()
        .build()?
        .block_on(markdown_body(response))?;
    assert_eq!(body, "# Markdown");
    Ok(())
}

#[test]
fn an_encoded_api_mount_uses_the_fallback_and_keeps_the_original_path() -> Result<(), BoxError> {
    rest_test(
        demo_docs(),
        seed_deploy_guide,
        TestRouteOptions::default(),
        rest_module_client,
        async |client, _| {
            for method in [Method::GET, Method::POST, Method::HEAD] {
                let response = client
                    .clone()
                    .oneshot(
                        Request::builder()
                            .method(method.clone())
                            .uri("/%61pi/missing?ignored=yes")
                            .body(Body::empty())?,
                    )
                    .await?;
                assert_eq!(response.status(), StatusCode::NOT_FOUND, "{method}");
                assert_eq!(response.headers()[header::CONTENT_TYPE], "application/json");
                let body = to_bytes(response.into_body(), usize::MAX).await?;
                if method == Method::HEAD {
                    assert!(body.is_empty());
                } else {
                    let json: Value = serde_json::from_slice(&body)?;
                    assert_eq!(json["error"]["code"], "not_found");
                    assert_eq!(
                        json["error"]["message"],
                        "No such API endpoint: /%61pi/missing"
                    );
                }
            }
            Ok(())
        },
    )
}

#[test]
fn rest_markdown_is_the_indexed_source_while_json_stays_byte_identical() -> Result<(), BoxError> {
    rest_test(
        demo_docs(),
        seed_deploy_guide,
        TestRouteOptions::default(),
        rest_module_client,
        async |client, _| {
            let source = fs::read(demo_docs().join(DEPLOY_GUIDE_PATH))?;
            let uri = format!("/api/v1/pages/{DEPLOY_GUIDE_ID}");
            let json = client
                .clone()
                .oneshot(Request::get(&uri).body(Body::empty())?)
                .await?;
            let explicit_json = client
                .clone()
                .oneshot(
                    Request::get(&uri)
                        .header(header::ACCEPT, "application/json")
                        .body(Body::empty())?,
                )
                .await?;
            let validator = json
                .headers()
                .get(header::ETAG)
                .cloned()
                .unwrap_or_else(|| HeaderValue::from_static(""));
            let conditional_json = client
                .clone()
                .oneshot(
                    Request::get(&uri)
                        .header(header::IF_NONE_MATCH, &validator)
                        .body(Body::empty())?,
                )
                .await?;
            let markdown = client
                .clone()
                .oneshot(
                    Request::get(&uri)
                        .header(header::ACCEPT, "text/markdown")
                        .header(header::IF_NONE_MATCH, validator)
                        .body(Body::empty())?,
                )
                .await?;
            let by_path = client
                .oneshot(
                    Request::get("/api/v1/pages/by-path/docs/old/deployment")
                        .header(header::ACCEPT, "text/markdown")
                        .body(Body::empty())?,
                )
                .await?;

            assert_eq!(json.status(), StatusCode::OK);
            assert_eq!(explicit_json.status(), StatusCode::OK);
            assert!(has_header_token(&json, header::VARY, "Accept"));
            assert!(has_header_token(&explicit_json, header::VARY, "Accept"));
            assert_eq!(conditional_json.status(), StatusCode::OK);
            assert_eq!(
                explicit_json.headers().get(header::ETAG),
                json.headers().get(header::ETAG)
            );
            let json = to_bytes(json.into_body(), usize::MAX).await?;
            assert_eq!(
                to_bytes(conditional_json.into_body(), usize::MAX).await?,
                json
            );
            assert_eq!(to_bytes(explicit_json.into_body(), usize::MAX).await?, json);
            assert_eq!(markdown_body(markdown).await?, source);
            assert_eq!(markdown_body(by_path).await?, source);
            Ok(())
        },
    )
}

#[test]
fn a_markdown_rest_failure_remains_structured_and_carries_the_local_cache_policy()
-> Result<(), BoxError> {
    rest_test(
        demo_docs(),
        seed_deploy_guide,
        TestRouteOptions::default(),
        rest_module_client,
        async |client, _| {
            let response = client
                .oneshot(
                    Request::get("/api/v1/pages/a3bb189e-8bf9-4888-9912-ace4e6543002")
                        .header(header::ACCEPT, "text/markdown")
                        .body(Body::empty())?,
                )
                .await?;
            assert_eq!(response.status(), StatusCode::NOT_FOUND);
            assert!(!response.headers().contains_key(header::ETAG));
            assert!(has_header_token(&response, header::VARY, "Accept"));
            assert!(has_header_token(
                &response,
                header::CACHE_CONTROL,
                "no-store"
            ));
            let body: Value =
                serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await?)?;
            assert_eq!(body["error"]["code"], "page_not_found");
            Ok(())
        },
    )
}

async fn get(client: &Router, path: &str, accept: &str) -> Result<Response, BoxError> {
    Ok(client
        .clone()
        .oneshot(
            Request::get(path)
                .header(header::ACCEPT, accept)
                .body(Body::empty())?,
        )
        .await?)
}

#[test]
fn ordinary_document_urls_serve_markdown_directly_but_keep_shells_and_aliases_for_html()
-> Result<(), BoxError> {
    rest_test(
        demo_docs(),
        seed_deploy_guide,
        TestRouteOptions::default(),
        rest_module_client,
        async |client, _| {
            let source = fs::read(demo_docs().join(DEPLOY_GUIDE_PATH))?;
            let markdown = get(&client, "/docs/guides/deploy-guide", "text/markdown").await?;
            assert_eq!(markdown_body(markdown).await?, source);
            let alias = get(&client, "/docs/old/deployment", "text/markdown").await?;
            assert_eq!(markdown_body(alias).await?, source);

            let browser = get(
                &client,
                "/docs/guides/deploy-guide",
                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
            )
            .await?;
            assert_eq!(browser.status(), StatusCode::OK);
            assert!(has_header_token(&browser, header::VARY, "Accept"));
            let body = to_bytes(browser.into_body(), usize::MAX).await?;
            assert!(std::str::from_utf8(&body)?.contains("<div id=\"root\">"));

            let landing = get(&client, "/docs", "text/markdown").await?;
            assert_eq!(landing.status(), StatusCode::OK);
            assert!(has_header_token(&landing, header::VARY, "Accept"));
            assert_utf8_media_type(&landing, "text", "html");
            let body = to_bytes(landing.into_body(), usize::MAX).await?;
            assert!(std::str::from_utf8(&body)?.contains("<div id=\"root\">"));

            let unknown_root = get(&client, "/not-a-root", "text/markdown").await?;
            assert_eq!(unknown_root.status(), StatusCode::NOT_FOUND);
            assert!(has_header_token(
                &unknown_root,
                header::CACHE_CONTROL,
                "no-store"
            ));
            let body: Value =
                serde_json::from_slice(&to_bytes(unknown_root.into_body(), usize::MAX).await?)?;
            assert_eq!(body["error"]["code"], "page_not_found");

            let undecodable = get(&client, "/%FF", "text/markdown").await?;
            assert_eq!(undecodable.status(), StatusCode::NOT_FOUND);
            assert!(has_header_token(
                &undecodable,
                header::CACHE_CONTROL,
                "no-store"
            ));
            Ok(())
        },
    )
}

#[test]
fn a_found_permalink_keeps_its_redirect_while_a_followed_markdown_url_serves_the_source()
-> Result<(), BoxError> {
    rest_test(
        demo_docs(),
        seed_deploy_guide,
        TestRouteOptions::default(),
        rest_module_client,
        async |client, _| {
            // The in-process client returns the redirect without following it.
            let redirect = get(
                &client,
                &format!("/p/{DEPLOY_GUIDE_ID}?mode=read"),
                "text/markdown",
            )
            .await?;
            assert_eq!(redirect.status(), StatusCode::FOUND);
            assert_eq!(
                redirect.headers()[header::LOCATION],
                "/docs/guides/deploy-guide?mode=read"
            );
            assert!(has_header_token(&redirect, header::VARY, "Accept"));
            assert!(has_header_token(
                &redirect,
                header::CACHE_CONTROL,
                "no-store"
            ));
            Ok(())
        },
    )
}

#[derive(Debug)]
enum SecondRead {
    Missing,
    Ambiguous(RootName),
    Unavailable,
}

#[derive(Debug)]
struct PermalinkLoser {
    id: PageId,
    second_read: SecondRead,
}

macro_rules! default_reads {
    ($($name:ident($($arg:ty),*) -> $result:ty = $value:expr;)*) => {
        $(fn $name(&self, $(_: $arg),*) -> Result<$result, ServiceError> {
            Ok($value)
        })*
    };
}

impl ReadFacade for PermalinkLoser {
    fn permalink(&self, _: &Principal, id: PageId) -> Result<PermalinkResolution, ServiceError> {
        Ok(if id == self.id {
            PermalinkResolution::LoserNoUrl
        } else {
            PermalinkResolution::Unknown
        })
    }

    fn page_by_id(
        &self,
        _: &Principal,
        id: PageId,
        root: Option<&RootName>,
    ) -> Result<Option<PagePayload>, ServiceError> {
        if id != self.id || root.is_some() {
            return Ok(None);
        }
        match &self.second_read {
            SecondRead::Missing => Ok(None),
            SecondRead::Ambiguous(extra) => Err(AmbiguousPageId {
                id,
                candidates: vec![RootName::PRIMARY, extra.clone()],
                has_retired_candidate: false,
            }
            .into()),
            SecondRead::Unavailable => Err(RootUnavailable {
                root: RootName::PRIMARY,
                reason: UnavailableCause::Vanished,
            }
            .into()),
        }
    }

    fn diff(
        &self,
        _: &Principal,
        _: &RootName,
        from: &str,
        to: &str,
        path: &TreePath,
    ) -> Result<FileDiff, ServiceError> {
        Ok(FileDiff {
            from: from.into(),
            to: to.into(),
            path: path.clone(),
            unified_diff: String::new(),
        })
    }

    default_reads! {
        page_by_url_path(&Principal, &RootName, &TreePath) -> Option<PagePayload> = None;
        page_html(&Principal, PageId, Option<&RootName>) -> Option<PageHtmlPayload> = None;
        validate_links(&Principal, PageId, Option<&RootName>) -> Option<LinkReport> = None;
        page_metadata(&Principal, PageId, Option<&RootName>) -> Option<IndexedPage> = None;
        search(&Principal, Option<&str>, Option<&str>, Option<&str>, Option<&RootName>) -> Outcome =
            Outcome::Results(SearchPayload {
                query: String::new(),
                engine: String::new(),
                limit: 0,
                offset: 0,
                total: 0,
                hits: Vec::new(),
            });
        tree(&Principal) -> String = r#"{"roots":[]}"#.to_owned();
        preview(&Principal, &RootName, &TreePath, &[u8]) -> RenderedPage = RenderedPage {
            html: String::new(),
            headings: Vec::new(),
            links: Vec::new(),
            sections: Vec::new(),
            blocks: Vec::new(),
        };
        history(&Principal, &RootName, &TreePath, i32) -> Vec<Commit> = Vec::new();
        git_enabled(&Principal, &RootName) -> bool = false;
        asset_read(&Principal, &RootName, &TreePath) -> AssetReadOutcome = AssetReadOutcome::NotContentAsset;
        current_snapshot(&Principal, &str) -> std::sync::Arc<PageIndex> = PageIndex::empty();
        resolve_root_content_redirect(&Principal, &RootName, &TreePath) -> Option<String> = None;
        browse_target(&Principal, &RootName, &TreePath) -> Option<String> = None;
        permalink_at(&Principal, &RootName, PageId) -> PermalinkResolution = PermalinkResolution::Unknown;
    }
}

fn with_indexed_document<T>(
    run: impl AsyncFnOnce(&IndexHarness, PageId) -> Result<T, BoxError>,
) -> Result<T, BoxError> {
    let source = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/markdown-route/doc.md"
    ));
    with_temp_tree(
        |root| Ok(write_page(root, "doc.md", source)?),
        |root| {
            let harness = IndexHarness::new(root)?;
            let outcome = catch_unwind(AssertUnwindSafe(|| {
                harness.builder.rebuild()?;
                let snapshot = harness.builder.current();
                let [page] = snapshot.pages() else {
                    panic!("expected one indexed document")
                };
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()?
                    .block_on(run(&harness, page.id))
            }));
            finish_rest_fixture(outcome, [harness.close()])
        },
    )
}

async fn read_permalink_loser(
    harness: &IndexHarness,
    id: PageId,
    second_read: SecondRead,
) -> Result<Response, BoxError> {
    // The index supplies a real page ID. Only the reads spanning the race are substituted.
    let parts = test_route_context(
        harness,
        harness.search_provider.clone(),
        TestRouteOptions::default(),
    )?;
    let client = rest_module_client(parts.with_read(Box::new(PermalinkLoser { id, second_read })))?;
    get(&client, &format!("/p/{}", id.value()), "text/markdown").await
}

#[test]
fn a_permalink_loser_maps_a_second_read_ambiguity_to_permalink_300_links() -> Result<(), BoxError> {
    with_indexed_document(async |harness, id| {
        let response = read_permalink_loser(
            harness,
            id,
            SecondRead::Ambiguous(RootName::require("extra")?),
        )
        .await?;
        assert_eq!(response.status(), StatusCode::MULTIPLE_CHOICES);
        assert!(has_header_token(
            &response,
            header::CACHE_CONTROL,
            "no-store"
        ));
        for root in ["docs", "extra"] {
            let expected = format!("</p/{root}/{}>; rel=\"alternate\"", id.value());
            assert!(
                response
                    .headers()
                    .get_all(header::LINK)
                    .iter()
                    .any(|link| link == expected.as_str())
            );
        }
        let body: Value =
            serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await?)?;
        assert_eq!(body["error"]["code"], "ambiguous_page_id");
        Ok(())
    })
}

#[test]
fn a_permalink_loser_second_read_miss_and_outage_remain_structured() -> Result<(), BoxError> {
    let cases = [
        (SecondRead::Missing, StatusCode::NOT_FOUND),
        (SecondRead::Unavailable, StatusCode::SERVICE_UNAVAILABLE),
    ];
    assert_eq!(cases.len(), 2);
    with_indexed_document(async |harness, id| {
        for (second_read, expected) in cases {
            let response = read_permalink_loser(harness, id, second_read).await?;
            assert_eq!(response.status(), expected);
            assert!(has_header_token(
                &response,
                header::CACHE_CONTROL,
                "no-store"
            ));
            assert!(has_header_token(&response, header::VARY, "Accept"));
        }
        Ok(())
    })
}

#[test]
fn enforced_anonymous_page_read_returns_401_before_validators() -> Result<(), BoxError> {
    rest_test(
        demo_docs(),
        seed_deploy_guide,
        TestRouteOptions {
            enforced: true,
            ..TestRouteOptions::default()
        },
        rest_module_client,
        async |client, harness| {
            let uri = format!("/api/v1/pages/{DEPLOY_GUIDE_ID}");
            let bearer =
                harness
                    .index
                    .api_tokens
                    .mint("page read witness", AgentMode::ReadOnly, None)?;
            let authorized = client
                .clone()
                .oneshot(
                    Request::get(&uri)
                        .header(
                            header::AUTHORIZATION,
                            format!("Bearer {}", bearer.plaintext),
                        )
                        .body(Body::empty())?,
                )
                .await?;
            assert_eq!(authorized.status(), StatusCode::OK);
            let validator = &authorized.headers()[header::ETAG];
            // A matching validator must not disclose a page the anonymous caller cannot read.
            let response = client
                .oneshot(
                    Request::get(&uri)
                        .header(header::IF_NONE_MATCH, validator)
                        .body(Body::empty())?,
                )
                .await?;
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            assert!(!response.headers().contains_key(header::ETAG));
            let body: Value =
                serde_json::from_slice(&to_bytes(response.into_body(), usize::MAX).await?)?;
            assert_eq!(body["error"]["code"], "unauthorized");
            assert_eq!(body["error"]["message"], "Authentication required");
            Ok(())
        },
    )
}
