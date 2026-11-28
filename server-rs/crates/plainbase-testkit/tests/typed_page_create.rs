//! Port of server/src/test/kotlin/com/plainbase/frameworks/ktor/TypedPageCreateTest.kt.

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;
use std::{fs, io};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::response::Response;
use http::{Request, StatusCode, header};
use plainbase_config::PlainbaseConfig;
use plainbase_domain::kt::{Clock, SystemClock};
use plainbase_domain::page::{FrontmatterParser, PageId};
use plainbase_domain::principal::{Agent, Human, Principal};
use plainbase_domain::repository::{
    AgentMode, DirtyPageRepository, ProposalRepository, Role, RoleRepository,
};
use plainbase_domain::service::{CitationFactory, IdProvider};
use plainbase_http::routes::compose_document;
use plainbase_markdown::FrontmatterReader;
use plainbase_testkit::IndexHarness;
use serde_json::json;
use tower::ServiceExt;

use support::ids::TestIdProvider;
use support::okf_oracle::{independent_header, independent_header_type};
use support::rest::{BoxError, TestRouteOptions, fixed_principal, test_route_context};
use support::rest_auth::primitive_content;
use support::rest_module::rest_module_client;
use support::rest_multiroot::finish_rest_fixture;
use support::rest_write::{WriteRestHarness, WriteRestOptions, write_rest_test};

pub mod support;

pub const FIRST_ID: &str = "01900000-0000-7000-8000-000000000001";
pub const CITATIONS: CitationFactory = CitationFactory;

/// Fields of a typed create request before serialization.
#[derive(Debug)]
pub struct TypedRequest<'a> {
    pub title: &'a str,
    pub slug: Option<&'a str>,
    pub page_type: &'a str,
    pub body: Option<&'a str>,
    pub folder: &'a str,
}

impl Default for TypedRequest<'_> {
    fn default() -> Self {
        Self {
            title: "Safe",
            slug: Some("safe"),
            page_type: "Reference",
            body: Some("body"),
            folder: "typed",
        }
    }
}

/// Builds the JSON body, omitting an empty folder and absent slug or body.
pub fn typed_request(request: TypedRequest<'_>) -> String {
    let fields = [
        ("root", Some("docs")),
        (
            "folder",
            (!request.folder.is_empty()).then_some(request.folder),
        ),
        ("title", Some(request.title)),
        ("slug", request.slug),
        ("type", Some(request.page_type)),
        ("body", request.body),
    ];
    let body = fields
        .into_iter()
        .filter_map(|(key, value)| value.map(|value| format!("\"{key}\":{}", json!(value))))
        .collect::<Vec<_>>()
        .join(",");
    format!("{{{body}}}")
}

/// Lone surrogates stay ASCII JSON escapes so they reach validation after strict UTF-8 decoding.
pub fn invalid_typed_requests() -> Result<Vec<(&'static str, String)>, BoxError> {
    let mut fixture: BTreeMap<String, Vec<String>> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/typed-page-create/invalid-values.json"
    )))?;
    let mut values = |key: &str| {
        fixture
            .remove(key)
            .ok_or_else(|| format!("missing invalid typed request values for {key}"))
    };
    let base = typed_request(TypedRequest::default());
    let mut invalid = Vec::new();
    let metadata_escapes = values("metadata_escapes")?;
    for (field, original) in [("title", "Safe"), ("slug", "safe"), ("type", "Reference")] {
        for escape in &metadata_escapes {
            invalid.push((
                field,
                base.replace(
                    &format!("\"{field}\":\"{original}\""),
                    &format!("\"{field}\":\"a{escape}b\""),
                ),
            ));
        }
    }
    for escape in values("body_escapes")? {
        invalid.push((
            "body",
            base.replace("\"body\":\"body\"", &format!("\"body\":\"a{escape}b\"")),
        ));
    }
    for value in values("blank_types")? {
        invalid.push((
            "type",
            typed_request(TypedRequest {
                page_type: &value,
                ..TypedRequest::default()
            }),
        ));
    }
    for kind in values("non_string_types")? {
        invalid.push((
            "decode",
            base.replace("\"type\":\"Reference\"", &format!("\"type\":{kind}")),
        ));
    }
    assert_eq!(invalid.len(), 34);
    Ok(invalid)
}

/// Walks the content tree without following directory links and counts regular-file targets.
pub fn file_count(root: &Path) -> io::Result<usize> {
    if !fs::symlink_metadata(root)?.is_dir() {
        return Ok(usize::from(root.is_file()));
    }
    let mut count = 0;
    for entry in fs::read_dir(root)? {
        count += file_count(&entry?.path())?;
    }
    Ok(count)
}

const TYPE_FIELDS: [&str; 2] = ["", r#","type":null"#];

fn demo_create(
    block: impl AsyncFnOnce(Router, &WriteRestHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    write_rest_test(
        Path::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../fixtures/demo-docs"
        )),
        |_| Ok(()),
        WriteRestOptions {
            id_provider: Some(Arc::new(TestIdProvider::default())),
            ..WriteRestOptions::default()
        },
        rest_module_client,
        block,
    )
}

fn enforced_create(
    ids: Arc<TestIdProvider>,
    seed_principal: impl FnOnce(&IndexHarness) -> Result<Principal, BoxError>,
    block: impl AsyncFnOnce(Router, &IndexHarness, &Path) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let root = tempfile::tempdir()?;
    let index = IndexHarness::new(root.path())?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        index.builder.rebuild()?;
        let principal = seed_principal(&index)?;
        let parts = test_route_context(
            &index,
            index.search_provider.clone(),
            TestRouteOptions {
                id_provider: Some(ids),
                enforced: true,
                agent_direct_commit_globs: Vec::new(),
                extract: Some(Box::new(fixed_principal(principal))),
                ..TestRouteOptions::default()
            },
        )?;
        let client = rest_module_client(parts)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        runtime.block_on(block(client, &index, root.path()))
    }));
    // The request runtime releases its database references before teardown, even on assertion failure.
    finish_rest_fixture(outcome, [index.close()])
}

async fn post_create(client: &Router, request: impl Into<Body>) -> Result<Response, BoxError> {
    Ok(client
        .clone()
        .oneshot(
            Request::post("/api/v1/pages")
                .header(header::CONTENT_TYPE, "application/json")
                .body(request.into())?,
        )
        .await?)
}

async fn response_text(response: Response) -> Result<String, BoxError> {
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn reserved_names_and_folders() -> impl Iterator<Item = (&'static str, &'static str)> {
    ["Index", "LOG"]
        .into_iter()
        .flat_map(|name| ["", "nested"].into_iter().map(move |folder| (name, folder)))
}

fn reserved_requests(name: &str, folder: &str) -> [String; 2] {
    [
        typed_request(TypedRequest {
            title: name,
            slug: None,
            folder,
            ..TypedRequest::default()
        }),
        typed_request(TypedRequest {
            slug: Some(name),
            folder,
            ..TypedRequest::default()
        }),
    ]
}

#[test]
fn omitted_and_explicit_null_type_retain_exact_legacy_bytes_including_reserved_filenames()
-> Result<(), BoxError> {
    for type_field in TYPE_FIELDS {
        demo_create(async |client, harness| {
            let response = post_create(
                &client,
                format!(r#"{{"root":"docs","folder":"legacy","title":"Index","body":"body"{type_field}}}"#),
            )
            .await?;
            assert_eq!(response.status(), StatusCode::CREATED);
            let expected = format!("---\nid: {FIRST_ID}\ntitle: \"Index\"\n---\n\nbody");
            assert_eq!(harness.disk_bytes("legacy/index.md")?, expected.as_bytes());
            let response = response_text(response).await?;
            assert_eq!(
                primitive_content(response.as_bytes(), &[], "content_hash")?,
                CITATIONS.content_hash(expected.as_bytes())
            );
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn omitted_and_null_type_preserve_legacy_noncharacters_and_separators_through_real_http_creation()
-> Result<(), BoxError> {
    let cases: Vec<(String, char, String)> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/typed-page-create/legacy-characters.json"
    )))?;
    assert_eq!(cases.len(), 4);
    for type_field in TYPE_FIELDS {
        for (escape, character, filename) in &cases {
            demo_create(async |client, harness| {
                let response = post_create(
                    &client,
                    format!(r#"{{"root":"docs","folder":"legacy","title":"Legacy {escape}","slug":"raw{escape}slug","body":"body{escape}"{type_field}}}"#),
                )
                .await?;
                let status = response.status();
                let response = response_text(response).await?;
                assert_eq!(status, StatusCode::CREATED, "{response}");
                let expected = format!(
                    "---\nid: {FIRST_ID}\ntitle: \"Legacy {character}\"\nslug: \"raw{character}slug\"\n---\n\nbody{character}"
                );
                assert_eq!(
                    harness.disk_bytes(&format!("legacy/{filename}"))?,
                    expected.as_bytes()
                );
                assert_eq!(
                    primitive_content(response.as_bytes(), &[], "content_hash")?,
                    CITATIONS.content_hash(expected.as_bytes())
                );
                Ok(())
            })?;
        }
    }
    Ok(())
}

#[test]
fn human_typed_creation_rejects_actual_reserved_title_and_slug_filenames_and_accepts_the_custom_slug_remedy()
-> Result<(), BoxError> {
    enforced_create(
        Arc::new(TestIdProvider::default()),
        |index| {
            index
                .role_repository
                .upsert("builtin", "editor", Role::Editor, SystemClock.now())?;
            Ok(Principal::Human(Human {
                issuer: "builtin".into(),
                external_id: "editor".into(),
            }))
        },
        async |client, index, root| {
            for (name, folder) in reserved_names_and_folders() {
                for request in reserved_requests(name, folder) {
                    let response = post_create(&client, request).await?;
                    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
                    let response = response_text(response).await?;
                    assert_eq!(
                        primitive_content(response.as_bytes(), &["error"], "code")?,
                        "invalid_create_request"
                    );
                    let message = primitive_content(response.as_bytes(), &["error"], "message")?;
                    assert!(
                        message.contains(&format!("{}.md", name.to_ascii_lowercase())),
                        "{message}"
                    );
                    assert!(message.contains("non-reserved slug"), "{message}");
                    assert!(!message.contains("Edit URL"), "{message}");
                    assert_eq!(file_count(root)?, 0);
                    assert!(index.dirty_pages.all()?.is_empty());
                    assert!(index.proposal_repository.all()?.is_empty());
                }
            }
            for (name, folder) in reserved_names_and_folders() {
                let slug = format!("{}-reference", name.to_ascii_lowercase());
                let request = typed_request(TypedRequest {
                    title: name,
                    slug: Some(&slug),
                    folder,
                    ..TypedRequest::default()
                });
                let response = post_create(&client, request).await?;
                let status = response.status();
                let clue = response_text(response).await?;
                assert_eq!(status, StatusCode::CREATED, "{clue}");
                let bytes = fs::read(root.join(folder).join(format!("{slug}.md")))?;
                assert_eq!(independent_header_type(&bytes)?, "Reference");
                let header = independent_header(&bytes)?;
                assert_eq!(header.string_value("title"), Some(name));
                assert_eq!(header.string_value("slug"), Some(slug.as_str()));
            }
            Ok(())
        },
    )
}

#[test]
fn typed_punctuation_unicode_and_numeric_looking_values_are_string_scalars_with_verbatim_bodies()
-> Result<(), BoxError> {
    let ([title, slug, body], types): ([String; 3], Vec<(String, String)>) =
        serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/typed-page-create/scalars.json"
        )))?;
    assert_eq!(types.len(), 6);
    for (page_type, quoted_type) in &types {
        demo_create(async |client, harness| {
            let request = typed_request(TypedRequest {
                title: &title,
                slug: Some(&slug),
                page_type,
                body: Some(&body),
                ..TypedRequest::default()
            });
            let response = post_create(&client, request).await?;
            let status = response.status();
            let response = response_text(response).await?;
            assert_eq!(status, StatusCode::CREATED, "{response}");
            let bytes = harness.disk_bytes("typed/typed-.md")?;
            let expected = format!(
                "---\nid: {FIRST_ID}\ntype: {quoted_type}\ntitle: \"A: \\\"quote\\\" \\\\ café 😀\"\nslug: \"typed-😀\"\n---\n\n{body}"
            );
            assert_eq!(bytes, expected.as_bytes());
            assert_eq!(independent_header_type(&bytes)?, *page_type);
            let header = independent_header(&bytes)?;
            assert_eq!(header.string_value("title"), Some(title.as_str()));
            assert_eq!(header.string_value("slug"), Some(slug.as_str()));
            assert_eq!(
                FrontmatterReader.parse(&bytes).scalar("type"),
                Some(page_type.as_str())
            );
            let decoded = std::str::from_utf8(&bytes)?;
            assert_eq!(
                decoded
                    .split_once("\n---\n\n")
                    .map_or(decoded, |(_, body)| body),
                body
            );
            assert!(decoded.starts_with(&format!("---\nid: {FIRST_ID}\ntype: ")));
            assert_eq!(
                CITATIONS.content_hash(&bytes),
                primitive_content(response.as_bytes(), &[], "content_hash")?
            );
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn invalid_typed_inputs_return_the_frozen_400_code_and_name_the_actual_validation_field_without_writes()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        let before = file_count(harness.root())?;
        for (field, request) in invalid_typed_requests()? {
            let response = post_create(&client, request.clone()).await?;
            let status = response.status();
            let response = response_text(response).await?;
            let clue = format!("field={field} request={request} response={response}");
            assert_eq!(status, StatusCode::BAD_REQUEST, "{clue}");
            assert_eq!(
                primitive_content(response.as_bytes(), &["error"], "code")?,
                "invalid_create_request",
                "{clue}"
            );
            let message = primitive_content(response.as_bytes(), &["error"], "message")?;
            if field != "decode" {
                assert!(message.contains(field), "{clue}");
            }
            if request.contains(r"\uFFFE") {
                for detail in [
                    "ISO control characters",
                    "U+FFFE/U+FFFF",
                    "U+2028/U+2029",
                    "unpaired Unicode surrogates",
                ] {
                    assert!(message.contains(detail), "missing {detail}: {clue}");
                }
            }
            assert_eq!(file_count(harness.root())?, before, "{clue}");
            assert!(harness.index.dirty_pages.all()?.is_empty(), "{clue}");
        }
        Ok(())
    })
}

#[test]
fn invalid_typed_agent_inputs_cannot_mint_a_page_id_or_file_a_degraded_proposal()
-> Result<(), BoxError> {
    let ids = Arc::new(TestIdProvider::default());
    enforced_create(
        ids.clone(),
        |index| {
            Ok(Principal::Agent(Agent {
                token_id: index
                    .api_tokens
                    .mint("typed-agent", AgentMode::Commit, None)?
                    .id,
            }))
        },
        async |client, index, root| {
            let invalid = invalid_typed_requests()?
                .into_iter()
                .map(|(_, request)| request);
            let reserved = reserved_names_and_folders()
                .flat_map(|(name, folder)| reserved_requests(name, folder));
            for request in invalid.chain(reserved) {
                let response = post_create(&client, request).await?;
                assert_eq!(response.status(), StatusCode::BAD_REQUEST);
                let response = response_text(response).await?;
                assert_eq!(
                    primitive_content(response.as_bytes(), &["error"], "code")?,
                    "invalid_create_request"
                );
            }
            assert!(index.proposal_repository.all()?.is_empty());
            assert!(index.dirty_pages.all()?.is_empty());
            assert_eq!(file_count(root)?, 0);
            assert_eq!(ids.next(), PageId::require(FIRST_ID)?);
            Ok(())
        },
    )
}

#[test]
fn escaped_json_surrogate_pairs_succeed_and_utf_8_preserves_astral_metadata_and_body()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        let response = post_create(
            &client,
            r#"{"root":"docs","folder":"typed","title":"Pair \uD83D\uDE00","slug":"pair","type":"Type \uD83D\uDE00","body":"\uD83D\uDE00\u2028\u2029"}"#,
        ).await?;
        assert_eq!(response.status(), StatusCode::CREATED);
        let bytes = harness.disk_bytes("typed/pair.md")?;
        let expected = format!(
            "---\nid: {FIRST_ID}\ntype: \"Type 😀\"\ntitle: \"Pair 😀\"\nslug: \"pair\"\n---\n\n😀\u{2028}\u{2029}"
        );
        assert_eq!(bytes, expected.as_bytes());
        assert_eq!(independent_header_type(&bytes)?, "Type 😀");
        Ok(())
    })
}

#[test]
fn typed_composition_is_capped_after_the_added_line_and_accepts_the_exact_byte_boundary()
-> Result<(), BoxError> {
    for overflow in [0, 1] {
        demo_create(async |client, harness| {
            let cap = usize::try_from(PlainbaseConfig::DEFAULT_MAX_WRITE_BODY_BYTES)?;
            let header =
                format!("---\nid: {FIRST_ID}\ntype: \"Reference\"\ntitle: \"Big\"\n---\n\n");
            // The cap applies to UTF-8 bytes, including the server-composed frontmatter.
            let body = "x".repeat(cap - header.len() + overflow);
            let request = typed_request(TypedRequest {
                title: "Big",
                slug: None,
                body: Some(&body),
                folder: "",
                ..TypedRequest::default()
            });
            assert!(request.len() <= cap);
            let before = file_count(harness.root())?;
            let response = post_create(&client, request).await?;
            if overflow == 0 {
                assert_eq!(response.status(), StatusCode::CREATED);
                assert_eq!(harness.disk_bytes("big.md")?, (header + &body).as_bytes());
            } else {
                assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);
                let response = response_text(response).await?;
                assert_eq!(
                    primitive_content(response.as_bytes(), &["error"], "code")?,
                    "body_too_large"
                );
                assert_eq!(file_count(harness.root())?, before);
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn independent_oracle_discriminates_the_legacy_nonprintable_output_from_valid_typed_composition()
-> Result<(), BoxError> {
    let utf16 = |value: &str| value.encode_utf16().collect::<Vec<_>>();
    let id = utf16(FIRST_ID);
    let kind = utf16("Reference");
    for character in ['\u{fffe}', '\u{ffff}'] {
        let title = utf16(&format!("Bad {character}"));
        let legacy = compose_document(&id, &title, None, None, None)?;
        assert!(independent_header(&legacy).is_err());
        assert!(compose_document(&id, &title, None, None, Some(&kind)).is_err());
    }
    let typed = compose_document(&id, &utf16("Good 😀"), None, None, Some(&kind))?;
    assert_eq!(independent_header_type(&typed)?, "Reference");
    Ok(())
}
