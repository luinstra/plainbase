//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/SearchGoldenTest.kt`.
//!
//! Compare the frozen parsed JSON shapes against the real index, using a seeded page ID
//! and a hash derived from the fixture bytes. Scores must be finite JSON numbers, but the
//! ranking engine can change their values. Use a sentinel independent of CJK tokenization.

use std::net::Ipv4Addr;
use std::path::Path;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::response::Response;
use http::{Request, StatusCode};
use hyper::server::conn::http1;
use indexmap::IndexMap;
use plainbase_domain::content::TreePath;
use plainbase_domain::kt;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::{IdMapRepository, Supersession};
use plainbase_domain::root::{RootName, RootedPath};
use plainbase_domain::service::SectionSplitter;
use plainbase_http::serve_http1;
use plainbase_protocol::{JsonText, JsonTree};
use plainbase_testkit::{with_temp_tree, write_page};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tower::ServiceExt;

use support::golden::RestGolden;
use support::rest::{BoxError, RestHarness, TestRouteOptions, rest_test};

pub mod support;
use support::rest_module::rest_module_client;

const SENTINEL_TERM: &str = "blameless";
const RUNBOOK_PATH: &str = "infra/incident-runbook.md";
const RUNBOOK_ID: &str = "0197c4f0-3d2e-7a18-9b6c-5e4f3a2b1c0d";

fn demo_docs() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/demo-docs"
    ))
}

fn seed_runbook(id_map: &dyn IdMapRepository) -> Result<(), BoxError> {
    id_map.bind(
        &RootedPath {
            root: RootName::PRIMARY,
            path: TreePath::require(RUNBOOK_PATH)?,
        },
        PageId::require(RUNBOOK_ID)?,
        false,
        &Supersession::none(),
    )?;
    Ok(())
}

fn golden_test(
    block: impl AsyncFnOnce(Router, &RestHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    rest_test(
        demo_docs(),
        seed_runbook,
        TestRouteOptions::default(),
        rest_module_client,
        block,
    )
}

async fn response_tree(response: Response, status: StatusCode) -> Result<JsonTree, BoxError> {
    assert_eq!(response.status(), status);
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    Ok(JsonTree::parse(std::str::from_utf8(&bytes)?)?)
}

/// Assert the JSON type before masking the score, so a quoted number cannot match the golden.
fn normalize_scores(mut body: JsonTree) -> JsonTree {
    let JsonTree::Object(fields) = &mut body else {
        panic!("expected a search response object");
    };
    let Some(JsonTree::Array(hits)) = fields.get_mut(&JsonText::from("hits")) else {
        panic!("expected a search hits array");
    };
    for hit in hits {
        let JsonTree::Object(hit) = hit else {
            panic!("expected a search hit object");
        };
        let score = hit
            .get_mut(&JsonText::from("score"))
            .expect("missing hit score");
        let JsonTree::Literal(number) = score else {
            panic!("score is not a JSON number: {score:?}");
        };
        let number = number
            .to_utf8()
            .expect("score text")
            .parse::<f64>()
            .expect("score is not a JSON number");
        assert!(number.is_finite(), "score is not finite: {number}");
        *score = JsonTree::String(JsonText::from("{{score}}"));
    }
    body
}

#[test]
fn get_api_v1_search_matches_the_frozen_sentinel_single_hit_golden_score_normalized()
-> Result<(), BoxError> {
    let runbook_hash = RestGolden::content_hash_of(&demo_docs().join(RUNBOOK_PATH))?;
    golden_test(async |client, harness| {
        // Prove the sentinel is unique across every searchable field, including substrings of
        // other tokens. The section is shorter than the snippet window, so its fragment is fixed.
        let snapshot = harness.index.builder.current();
        let mut matching = 0;
        for page in snapshot.pages() {
            for doc in SectionSplitter
                .split(page, &snapshot.render_sections(page))?
                .sections
            {
                let haystack = [Some(doc.title), doc.heading, Some(doc.body), doc.owner]
                    .into_iter()
                    .flatten()
                    .chain(doc.tags)
                    .chain(doc.aliases)
                    .collect::<Vec<_>>()
                    .join("\n");
                if kt::lowercase(&haystack).contains(SENTINEL_TERM) {
                    matching += 1;
                }
            }
        }
        assert_eq!(matching, 1);

        let request =
            Request::get(format!("/api/v1/search?q={SENTINEL_TERM}")).body(Body::empty())?;
        let body = response_tree(client.oneshot(request).await?, StatusCode::OK).await?;
        let substitutions = IndexMap::from([("content_hash", runbook_hash.as_str())]);
        assert_eq!(
            normalize_scores(body.clone()),
            RestGolden::load("search-sentinel-hit.json", &substitutions)?
        );

        // Keep the explicit present-null check alongside the frozen shape.
        let JsonTree::Object(fields) = &body else {
            panic!("expected a search response object")
        };
        let Some(JsonTree::Array(hits)) = fields.get(&JsonText::from("hits")) else {
            panic!("expected a search hits array")
        };
        let [JsonTree::Object(hit)] = hits.as_slice() else {
            panic!("expected a single search hit object")
        };
        let Some(JsonTree::Object(citation)) = hit.get(&JsonText::from("citation")) else {
            panic!("expected a citation object")
        };
        assert_eq!(
            citation.get(&JsonText::from("commit")),
            Some(&JsonTree::Null)
        );
        Ok(())
    })
}

#[test]
fn get_api_v1_search_matches_the_frozen_zero_hit_golden_empty_result_is_success_a1()
-> Result<(), BoxError> {
    golden_test(async |client, _| {
        let request = Request::get("/api/v1/search?q=xyzzyplugh").body(Body::empty())?;
        let actual = response_tree(client.oneshot(request).await?, StatusCode::OK).await?;
        assert_eq!(
            actual,
            RestGolden::load("search-zero-hit.json", &IndexMap::new())?
        );
        Ok(())
    })
}

#[test]
fn invalid_query_error_envelopes_match_the_frozen_goldens_a1_a5_messages_name_the_rule()
-> Result<(), BoxError> {
    golden_test(async |client, _| {
        // Missing and whitespace-only q violate the same rule and share one envelope.
        let cases: Vec<_> = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/search-golden/invalid-queries.tsv"
        ))
        .lines()
        .collect();
        assert_eq!(cases.len(), 7);
        for case in cases {
            let (uri, golden) = case.split_once('\t').expect("URI and golden name");
            let request = Request::get(uri).body(Body::empty())?;
            let actual = response_tree(
                client.clone().oneshot(request).await?,
                StatusCode::BAD_REQUEST,
            )
            .await?;
            assert_eq!(actual, RestGolden::load(golden, &IndexMap::new())?, "{uri}");
        }
        Ok(())
    })
}

#[test]
fn the_malformed_percent_encoding_envelope_matches_the_frozen_golden_a1_family_raw_socket_never_a_500()
-> Result<(), BoxError> {
    golden_test(async |client, _| {
        // Send the bare percent sign over HTTP/1 so no URL builder can escape it.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("bind raw HTTP loopback listener");
        let address = listener.local_addr()?;
        let serve = async {
            let (stream, _) = listener.accept().await?;
            let mut engine = http1::Builder::new();
            engine.auto_date_header(false);
            serve_http1(&engine, stream, move |request| {
                client.clone().oneshot(request.map(Body::new))
            })
            .await?;
            Ok::<_, BoxError>(())
        };
        let request = async {
            let mut stream = TcpStream::connect(address).await?;
            stream
                .write_all(b"GET /api/v1/search?q=% HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .await?;
            let mut bytes = Vec::new();
            stream.read_to_end(&mut bytes).await?;
            Ok::<_, BoxError>(String::from_utf8(bytes)?)
        };
        // Guard against a hung exchange. The wire assertions below determine correctness.
        let (_, response) = tokio::time::timeout(Duration::from_secs(60), async {
            tokio::try_join!(serve, request)
        })
        .await
        .expect("raw HTTP exchange hung for 60 seconds")?;
        let (head, body) = response
            .split_once("\r\n\r\n")
            .expect("HTTP/1 header terminator");
        assert_eq!(head.split("\r\n").next(), Some("HTTP/1.1 400 Bad Request"));
        assert_eq!(
            JsonTree::parse(body)?,
            RestGolden::load("error-invalid-query-encoding.json", &IndexMap::new())?
        );
        Ok(())
    })
}

#[test]
fn nullable_hit_fields_serialize_present_and_null_on_the_wire_a2_url_heading_id_heading_text_commit()
-> Result<(), BoxError> {
    let source = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/search-golden/slug-collision.md"
    ));
    // A same-folder collision gives one page no URL. Both pages lack headings, so each hit is page-level.
    with_temp_tree(
        |root| {
            write_page(root, "a/zebra.md", source)?;
            write_page(root, "a/zulu.md", source)?;
            Ok(())
        },
        |root| {
            rest_test(
                root,
                |_| Ok(()),
                TestRouteOptions::default(),
                rest_module_client,
                async |client, _| {
                    let request = Request::get("/api/v1/search?q=quagga").body(Body::empty())?;
                    let response = client.oneshot(request).await?;
                    assert_eq!(response.status(), StatusCode::OK);
                    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
                    let body: Value = serde_json::from_slice(&bytes)?;
                    let hits = body["hits"].as_array().ok_or("expected a hits array")?;
                    let [first, second] = hits.as_slice() else {
                        return Err(format!("expected two hits, got {}", hits.len()).into());
                    };
                    let urls = [first.get("url"), second.get("url")];
                    let expected_url = Value::from("/docs/a/clash");
                    assert!(
                        urls == [Some(&expected_url), Some(&Value::Null)]
                            || urls == [Some(&Value::Null), Some(&expected_url)],
                        "expected one canonical URL and one present-null URL, got {urls:?}"
                    );
                    for hit in hits {
                        assert_eq!(hit.get("heading_id"), Some(&Value::Null));
                        assert_eq!(hit.get("heading_text"), Some(&Value::Null));
                        assert_eq!(hit["heading_path"].as_array().map(Vec::len), Some(0));
                        let citation = hit["citation"]
                            .as_object()
                            .ok_or("expected a citation object")?;
                        assert_eq!(citation.get("commit"), Some(&Value::Null));
                        assert_eq!(citation.get("heading_id"), Some(&Value::Null));
                    }
                    Ok(())
                },
            )
        },
    )
}
