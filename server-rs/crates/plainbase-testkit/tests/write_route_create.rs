//! Port of `WriteRouteCreateTest.kt`.
//!
//! The write harness copies the fixture tree, and a fresh deterministic provider makes the
//! created page addressable by a known ID. The response, disk bytes and read-back pin the
//! server-owned path and slug, actual YAML escaping, content hash and ETag. Adversarial titles
//! exercise exact quotes and backslashes without becoming part of the permanent wire goldens.
//!
//! Search on the first request proves the rebuild has already synchronized search. Same-file
//! races count the winner, loser and written files. Existing files, including zero-byte crash
//! residue, stay intact, and absent folders are created. Off-Git and recording history hooks
//! share the same path. A failed post-write hook leaves the bytes and recovery mark with a 201.
//!
//! Invalid JSON, malformed UTF-8, blank titles, unsafe folder characters and multiline metadata
//! are deterministic client errors with no write. The folder checks stop symlink escapes,
//! ignored paths and scan-skipped sidecars from becoming invisible writes. A regular file in
//! place of a folder is a permanent client error. Media-type and streamed request size checks
//! precede creation, and the byte limit also applies after adding frontmatter.
//!
//! A new write publishes full content at once. NFC-equivalent paths added after the scan still
//! count. The writer reuses an equivalent parent and follows the scan's raw-byte winner when
//! parents collide. Byte-preserving filesystems expose distinct NFC/NFD spellings, while a
//! folding filesystem can represent both with one directory. When case-variant folders are
//! distinct, their URL collision is serialized even when the disjoint files cannot race for the
//! same name. A case-insensitive filesystem resolves them to one folder instead. Occupied
//! canonical URLs and live aliases keep their owners, while a dangling alias leaves the URL
//! available for creation.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::symlink;
use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::response::Response;
use http::{HeaderValue, Method, Request, StatusCode, header, request};
use http_body_util::BodyExt;
use plainbase_config::PlainbaseConfig;
use plainbase_domain::content::{Nfc, RawByteOrder, TreePath};
use plainbase_domain::history::{CommitIdentity, HistoryError};
use plainbase_domain::kt;
use plainbase_domain::page::PageId;
use plainbase_domain::repository::DirtyPageRepository;
use plainbase_domain::root::{RootName, RootedPageId, RootedPath};
use plainbase_domain::service::{CitationFactory, WriteHistoryHook};
use plainbase_fs::close_file;
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};
use tokio::sync::Barrier;
use tower::ServiceExt;

use support::rest::BoxError;
use support::rest_auth::primitive_content;
use support::rest_write::{WriteRestHarness, WriteRestOptions, write_rest_test};

pub mod support;
use support::ids;
pub use support::okf_oracle;
use support::rest_module::rest_module_client;

pub const CITATIONS: CitationFactory = CitationFactory;
pub const FIRST_ID: &str = "01900000-0000-7000-8000-000000000001";

pub fn id_provider() -> Arc<ids::TestIdProvider> {
    Arc::new(ids::TestIdProvider::new(1))
}

pub fn demo_docs() -> &'static Path {
    Path::new(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../fixtures/demo-docs"
    ))
}

pub fn json_content_type() -> HeaderValue {
    HeaderValue::from_static("application/json")
}

pub async fn obj(response: Response) -> Result<Map<String, Value>, BoxError> {
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub async fn error_json(response: Response) -> Result<Map<String, Value>, BoxError> {
    match obj(response).await?.remove("error") {
        Some(Value::Object(error)) => Ok(error),
        _ => Err("response must contain an error object".into()),
    }
}

/// Do not descend through directory symlinks. A symlink to a regular file still counts.
pub fn count_files(root: &Path) -> io::Result<i32> {
    let kind = root.symlink_metadata()?.file_type();
    if kind.is_dir() {
        fs::read_dir(root)?.try_fold(0_i32, |count, entry| {
            Ok(count.wrapping_add(count_files(&entry?.path())?))
        })
    } else {
        Ok(i32::from(
            kind.is_file() || (kind.is_symlink() && root.is_file()),
        ))
    }
}

/// The advertised length is independent of the bytes read from the stream to check the cap.
pub fn lying_length_json_content(
    request: request::Builder,
    bytes: Vec<u8>,
    advertised_length: u64,
) -> Result<Request<Body>, http::Error> {
    request
        .header(header::CONTENT_TYPE, json_content_type())
        .header(header::CONTENT_LENGTH, advertised_length)
        .body(Body::from_stream(Body::from(bytes).into_data_stream()))
}

fn create_rest_test(
    fixture_root: &Path,
    options: WriteRestOptions<'_>,
    block: impl AsyncFnOnce(Router, &WriteRestHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    write_rest_test(
        fixture_root,
        |_| Ok(()),
        WriteRestOptions {
            id_provider: Some(id_provider()),
            ..options
        },
        rest_module_client,
        block,
    )
}

fn demo_create(
    block: impl AsyncFnOnce(Router, &WriteRestHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    create_rest_test(demo_docs(), WriteRestOptions::default(), block)
}

async fn post_create(client: &Router, body: impl Into<Body>) -> Result<Response, BoxError> {
    let request = Request::builder()
        .method(Method::POST)
        .uri("/api/v1/pages")
        .header(header::CONTENT_TYPE, json_content_type())
        .body(body.into())?;
    Ok(client.clone().oneshot(request).await?)
}

async fn get(client: &Router, uri: &str) -> Result<Response, BoxError> {
    let request = Request::builder().uri(uri).body(Body::empty())?;
    Ok(client.clone().oneshot(request).await?)
}

#[test]
fn enforced_anonymous_create_returns_401() -> Result<(), BoxError> {
    create_rest_test(
        demo_docs(),
        WriteRestOptions {
            enforced: true,
            ..WriteRestOptions::default()
        },
        async |client, harness| {
            let post = post_create(
                &client,
                r##"{"root":"docs","folder":"guides","title":"New Page","body":"# New\n\nx\n"}"##,
            )
            .await?;
            assert_eq!(post.status(), StatusCode::UNAUTHORIZED);
            let error = error_json(post).await?;
            assert_eq!(error["code"], "unauthorized");
            assert_eq!(error["message"], "Authentication required");
            assert!(matches!(
                harness.disk_bytes("guides/new-page.md"),
                Err(error) if error.kind() == io::ErrorKind::NotFound
            ));
            Ok(())
        },
    )
}

#[test]
fn a_post_creates_a_page_at_the_a4_path_with_composed_frontmatter_body_201_content_hash_etag()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        let post = post_create(
            &client,
            r##"{"root":"docs","folder":"guides","title":"New Page","body":"# New\n\nx\n"}"##,
        )
        .await?;
        assert_eq!(post.status(), StatusCode::CREATED);
        let etag = post.headers()[header::ETAG].clone();
        let body = obj(post).await?;
        let hash = body["content_hash"].as_str().expect("content hash string");
        assert_eq!(etag.to_str()?, format!("\"{hash}\""));
        assert!(!body.contains_key("warning"));

        let on_disk = harness.disk_bytes("guides/new-page.md")?;
        assert_eq!(CITATIONS.content_hash(&on_disk), hash);
        let text = String::from_utf8_lossy(&on_disk);
        assert!(text.contains(&format!("id: {FIRST_ID}")));
        assert!(text.contains("title: \"New Page\""));
        assert!(text.contains("# New\n\nx\n"));
        Ok(())
    })
}

#[test]
fn the_created_page_reads_back_by_its_seeded_id_path_materialized_id_title_body()
-> Result<(), BoxError> {
    demo_create(async |client, _| {
        let post = post_create(
            &client,
            r##"{"root":"docs","folder":"guides","title":"Read Me","body":"# Read Me\n\nthe body.\n"}"##,
        )
        .await?;
        assert_eq!(post.status(), StatusCode::CREATED);

        let got = get(&client, &format!("/api/v1/pages/{FIRST_ID}")).await?;
        assert_eq!(got.status(), StatusCode::OK);
        let page = obj(got).await?;
        assert_eq!(page["path"], "guides/read-me.md");
        assert_eq!(page["title"], "Read Me");
        let materialized = &page["id_materialized"];
        let primitive_text = materialized
            .as_str()
            .map_or_else(|| materialized.to_string(), str::to_owned);
        assert_eq!(primitive_text, "true");
        assert_eq!(page["frontmatter"]["id"], FIRST_ID);
        assert!(page["markdown"].as_str().unwrap().contains("the body."));
        Ok(())
    })
}

#[test]
fn an_adversarial_title_composes_to_valid_yaml_and_the_served_title_equals_what_was_sent()
-> Result<(), BoxError> {
    let titles: Vec<String> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/write-route-create/adversarial-titles.json"
    )))?;
    assert_eq!(titles.len(), 11);
    for (i, title) in titles.iter().enumerate() {
        // A fresh provider makes every title addressable by the same known ID.
        demo_create(async |client, _| {
            let body = json!({"root": "docs", "folder": "titles", "title": title, "slug": format!("case-{i}")});
            let post = post_create(&client, body.to_string()).await?;
            assert_eq!(post.status(), StatusCode::CREATED, "{title:?}");

            let got = get(&client, &format!("/api/v1/pages/{FIRST_ID}")).await?;
            assert_eq!(got.status(), StatusCode::OK, "{title:?}");
            assert_eq!(obj(got).await?["title"], title.as_str());
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn the_new_page_is_searchable_on_the_first_request_after_the_post_rebuild_synced_search()
-> Result<(), BoxError> {
    let sentinel = "zzqplainbasecreatesentinel";
    demo_create(async |client, _| {
        let post = post_create(
            &client,
            json!({"root": "docs", "folder": "guides", "title": "Sentinel Page",
                "body": format!("# Sentinel\n\n{sentinel} here.\n")})
            .to_string(),
        )
        .await?;
        assert_eq!(post.status(), StatusCode::CREATED);

        // The sentinel only occurs in the new body, and the first query must already find it.
        let search = get(&client, &format!("/api/v1/search?q={sentinel}")).await?;
        assert_eq!(search.status(), StatusCode::OK);
        let bytes = to_bytes(search.into_body(), usize::MAX).await?;
        assert!(String::from_utf8_lossy(&bytes).contains("guides/sentinel-page.md"));
        Ok(())
    })
}

#[test]
fn two_concurrent_posts_of_the_same_folder_slug_yield_exactly_one_201_and_one_409_page_exists()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        let ready = Barrier::new(2);
        let race = async || {
            ready.wait().await;
            post_create(
                &client,
                r#"{"root":"docs","folder":"guides","title":"Racer","slug":"racer"}"#,
            )
            .await
        };
        // Release both requests together so the real pipeline has to arbitrate the same target.
        let (first, second) = tokio::join!(race(), race());
        let mut responses = [first?, second?];
        responses.sort_by_key(Response::status);
        let [created, conflict] = responses;
        assert_eq!(created.status(), StatusCode::CREATED);
        assert_eq!(conflict.status(), StatusCode::CONFLICT);
        let error = error_json(conflict).await?;
        assert_eq!(error["code"], "page_exists");
        assert_eq!(error["path"], "guides/racer.md");
        assert!(harness.root().join("guides/racer.md").exists());
        Ok(())
    })
}

#[test]
fn a_post_onto_an_existing_fixture_path_is_409_page_exists_and_does_not_clobber_the_file()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        let before = harness.disk_bytes("guides/deploy-guide.md")?;
        let post = post_create(
            &client,
            r#"{"root":"docs","folder":"guides","slug":"deploy-guide","title":"Collide"}"#,
        )
        .await?;
        assert_eq!(post.status(), StatusCode::CONFLICT);
        let error = error_json(post).await?;
        assert_eq!(error["code"], "page_exists");
        assert_eq!(error["path"], "guides/deploy-guide.md");
        assert_eq!(harness.disk_bytes("guides/deploy-guide.md")?, before);
        Ok(())
    })
}

#[derive(Debug, Default)]
struct RecordingHook(Mutex<Option<(String, Vec<u8>)>>);

impl WriteHistoryHook for RecordingHook {
    fn commit(
        &self,
        _: &RootName,
        path: &TreePath,
        bytes: &[u8],
        _: Option<&CommitIdentity>,
        _: Option<&CommitIdentity>,
    ) -> Result<Option<String>, HistoryError> {
        *self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some((path.value().to_owned(), bytes.to_vec()));
        Ok(None)
    }
}

#[test]
fn a_create_flows_through_the_history_hook_seam_off_git_no_op_and_a_recording_hook()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        let post = post_create(
            &client,
            r#"{"root":"docs","folder":"guides","title":"Off Git"}"#,
        )
        .await?;
        assert_eq!(post.status(), StatusCode::CREATED);
        assert!(harness.root().join("guides/off-git.md").exists());
        Ok(())
    })?;

    let recording = Arc::new(RecordingHook::default());
    create_rest_test(
        demo_docs(),
        WriteRestOptions {
            history_hook: Some(recording.clone()),
            ..WriteRestOptions::default()
        },
        async |client, harness| {
            let post = post_create(
                &client,
                r#"{"root":"docs","folder":"guides","title":"On Git"}"#,
            )
            .await?;
            assert_eq!(post.status(), StatusCode::CREATED);
            let (path, bytes) = recording
                .0
                .lock()
                .unwrap()
                .take()
                .expect("create called history");
            assert_eq!(path, "guides/on-git.md");
            assert_eq!(bytes, harness.disk_bytes("guides/on-git.md")?);
            Ok(())
        },
    )
}

#[derive(Debug)]
struct FailingHook;

impl WriteHistoryHook for FailingHook {
    fn commit(
        &self,
        _: &RootName,
        _: &TreePath,
        _: &[u8],
        _: Option<&CommitIdentity>,
        _: Option<&CommitIdentity>,
    ) -> Result<Option<String>, HistoryError> {
        Err(HistoryError::Other(io::Error::other("history boom").into()))
    }
}

#[test]
fn a_post_write_hook_failure_on_create_is_201_with_warning_reindex_deferred_the_bytes_are_on_disk()
-> Result<(), BoxError> {
    create_rest_test(
        demo_docs(),
        WriteRestOptions {
            history_hook: Some(Arc::new(FailingHook)),
            ..WriteRestOptions::default()
        },
        async |client, harness| {
            let post = post_create(
                &client,
                r#"{"root":"docs","folder":"guides","title":"Deferred"}"#,
            )
            .await?;
            assert_eq!(post.status(), StatusCode::CREATED);
            assert_eq!(obj(post).await?["warning"]["code"], "reindex_deferred");
            assert!(harness.root().join("guides/deferred.md").exists());
            assert!(!harness.index.dirty_pages.all()?.is_empty());
            Ok(())
        },
    )
}

#[test]
fn a_blank_title_a_traversal_folder_or_malformed_json_is_400_invalid_create_request()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        let before = count_files(harness.root())?;
        for body in [
            r#"{"root":"docs","folder":"guides","title":"   "}"#,
            r#"{"root":"docs","folder":"../x","title":"Escape"}"#,
            r#"{"root":"docs","folder":"guides","title":"#,
        ] {
            let post = post_create(&client, body).await?;
            assert_eq!(post.status(), StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(error_json(post).await?["code"], "invalid_create_request");
        }
        assert_eq!(count_files(harness.root())?, before);
        Ok(())
    })
}

#[test]
fn malformed_content_type_is_rejected_before_reading_the_body() -> Result<(), BoxError> {
    demo_create(async |client, _| {
        for content_type in ["broken, application/json", "application/json,"] {
            let body =
                Body::new(Body::from("unread body").map_frame(move |_| {
                    panic!("read body for malformed Content-Type {content_type}")
                }));
            let post = client
                .clone()
                .oneshot(
                    Request::post("/api/v1/pages")
                        .header(header::CONTENT_TYPE, content_type)
                        // A refused Expect request does not trigger the connection drain.
                        .header(header::EXPECT, "100-continue")
                        .body(body)?,
                )
                .await?;
            assert_eq!(post.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
            assert_eq!(error_json(post).await?["code"], "unsupported_media_type");
        }

        for (content_type, title) in [
            ("application/json;", "With Trailing Semicolon"),
            ("application/json; ;charset=utf-8;;", "With Empty Slots"),
            ("application/json; charset=utf-8", "With Charset"),
            (
                r#"application/json; example="one,two""#,
                "With Quoted Comma",
            ),
        ] {
            let post = client
                .clone()
                .oneshot(
                    Request::post("/api/v1/pages")
                        .header(header::CONTENT_TYPE, content_type)
                        .body(Body::from(
                            json!({"root": "docs", "title": title}).to_string(),
                        ))?,
                )
                .await?;
            assert_eq!(post.status(), StatusCode::CREATED, "{content_type}");
        }
        Ok(())
    })
}

#[test]
fn typed_reserved_filename_takes_precedence_over_an_unpaired_surrogate_in_the_folder()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        let before = count_files(harness.root())?;
        let post = post_create(
            &client,
            r#"{"root":"docs","folder":"\uD800","title":"index","type":"Reference"}"#,
        )
        .await?;
        assert_eq!(post.status(), StatusCode::BAD_REQUEST);
        let error = error_json(post).await?;
        assert_eq!(error["code"], "invalid_create_request");
        assert_eq!(
            error["message"],
            "Type-bearing concepts cannot use index.md; choose another title or supply a non-reserved slug"
        );
        assert_eq!(count_files(harness.root())?, before);
        Ok(())
    })
}

#[test]
fn enforced_anonymous_create_refuses_a_lone_surrogate_in_the_folder() -> Result<(), BoxError> {
    create_rest_test(
        demo_docs(),
        WriteRestOptions {
            enforced: true,
            ..WriteRestOptions::default()
        },
        async |client, harness| {
            let before = count_files(harness.root())?;
            let post = post_create(
                &client,
                r#"{"root":"docs","folder":"\uD800","title":"Page"}"#,
            )
            .await?;
            assert_eq!(post.status(), StatusCode::BAD_REQUEST);
            assert_eq!(error_json(post).await?["code"], "invalid_create_request");
            assert_eq!(count_files(harness.root())?, before);
            Ok(())
        },
    )
}

#[test]
fn auth_off_create_rejects_an_unpaired_surrogate_folder_without_writing() -> Result<(), BoxError> {
    demo_create(async |client, harness| {
        let before = count_files(harness.root())?;
        let post = post_create(
            &client,
            r#"{"root":"docs","folder":"\uD800","title":"Page"}"#,
        )
        .await?;
        assert_eq!(post.status(), StatusCode::BAD_REQUEST);
        let error = error_json(post).await?;
        assert_eq!(error["code"], "invalid_create_request");
        assert_eq!(
            error["message"],
            "folder is not a valid content-relative path: '?'"
        );
        assert_eq!(count_files(harness.root())?, before);
        Ok(())
    })
}

#[test]
fn a_supplied_slug_drives_the_filename_and_the_canonical_url_slug() -> Result<(), BoxError> {
    demo_create(async |client, harness| {
        let post = post_create(
            &client,
            r#"{"root":"docs","folder":"guides","title":"Long Title","slug":"short"}"#,
        )
        .await?;
        assert_eq!(post.status(), StatusCode::CREATED);
        assert!(harness.root().join("guides/short.md").exists());

        let got = obj(get(&client, &format!("/api/v1/pages/{FIRST_ID}")).await?).await?;
        assert_eq!(got["slug"], "short");
        assert!(got["url"].as_str().unwrap().ends_with("short"));
        Ok(())
    })
}

#[test]
fn a_post_into_a_not_yet_existing_folder_creates_the_dirs_and_round_trips() -> Result<(), BoxError>
{
    demo_create(async |client, harness| {
        let post = post_create(
            &client,
            r#"{"root":"docs","folder":"brand/new","title":"x"}"#,
        )
        .await?;
        assert_eq!(post.status(), StatusCode::CREATED);
        assert!(harness.root().join("brand/new/x.md").exists());

        let got = get(&client, &format!("/api/v1/pages/{FIRST_ID}")).await?;
        assert_eq!(got.status(), StatusCode::OK);
        assert_eq!(obj(got).await?["path"], "brand/new/x.md");
        Ok(())
    })
}

#[test]
fn a_0_byte_crash_residue_md_is_honored_409_page_exists_no_clobber_and_indexes_as_an_empty_page()
-> Result<(), BoxError> {
    let tree = tempfile::Builder::new()
        .prefix("plainbase-create-residue")
        .tempdir()?;
    // The file represents a crash after reserving the target, before any content was published.
    close_file(fs::File::create(tree.path().join("residue.md"))?)?;
    create_rest_test(
        tree.path(),
        WriteRestOptions::default(),
        async |client, harness| {
            let read = get(&client, "/api/v1/pages/by-path/docs/residue").await?;
            assert_eq!(read.status(), StatusCode::OK);
            assert_eq!(obj(read).await?["path"], "residue.md");

            let post = post_create(
                &client,
                r#"{"root":"docs","folder":"","slug":"residue","title":"Clobber Me"}"#,
            )
            .await?;
            assert_eq!(post.status(), StatusCode::CONFLICT);
            let error = error_json(post).await?;
            assert_eq!(error["code"], "page_exists");
            assert_eq!(error["path"], "residue.md");
            assert!(harness.disk_bytes("residue.md")?.is_empty());
            Ok(())
        },
    )
}

fn create_request_fixture(name: &str) -> Result<&'static str, BoxError> {
    let requests: BTreeMap<String, &RawValue> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/write-route-create/requests.json"
    )))?;
    assert_eq!(requests.len(), 26);
    requests
        .get(name)
        .map(|request| request.get())
        .ok_or_else(|| format!("missing create request fixture {name}").into())
}

async fn create_response_text(response: Response) -> Result<String, BoxError> {
    let bytes = to_bytes(response.into_body(), usize::MAX).await?;
    Ok(kt::decode_to_string(&bytes))
}

async fn response_primitive(
    response: Response,
    parents: &[&'static str],
    field: &'static str,
) -> Result<String, BoxError> {
    let text = create_response_text(response).await?;
    Ok(primitive_content(text.as_bytes(), parents, field)?)
}

async fn assert_invalid_create_request(post: Response) -> Result<(), BoxError> {
    assert_eq!(post.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        response_primitive(post, &["error"], "code").await?,
        "invalid_create_request"
    );
    Ok(())
}

#[test]
fn a_create_refuses_a_symlinked_out_of_root_folder_and_an_ignored_folder_p1_containment()
-> Result<(), BoxError> {
    {
        let outside = tempfile::Builder::new()
            .prefix("plainbase-create-outside")
            .tempdir()?;
        demo_create(async |client, harness| {
            symlink(outside.path(), harness.root().join("escape"))?;
            let post = post_create(&client, create_request_fixture("symlink")?).await?;
            assert_invalid_create_request(post).await?;
            assert!(fs::read_dir(outside.path())?.next().transpose()?.is_none());
            Ok(())
        })?;
    }

    demo_create(async |client, harness| {
        // A scan would skip this folder, so success would publish a page the reader never sees.
        let before = count_files(harness.root())?;
        let post = post_create(&client, create_request_fixture("ignored")?).await?;
        assert_invalid_create_request(post).await?;
        assert_eq!(count_files(harness.root())?, before);
        Ok(())
    })
}

#[test]
fn a_title_or_slug_containing_a_newline_delimiter_injection_is_400_invalid_create_request()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        let before = count_files(harness.root())?;
        for name in ["title_newline", "slug_newline"] {
            // Metadata stays on one line so it cannot introduce another frontmatter fence.
            let post = post_create(&client, create_request_fixture(name)?).await?;
            assert_invalid_create_request(post).await?;
        }
        assert_eq!(count_files(harness.root())?, before);
        Ok(())
    })
}

#[test]
fn an_over_cap_create_body_is_413_body_too_large_lying_content_length_and_streamed_nothing_written()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        let before = count_files(harness.root())?;
        let cap = PlainbaseConfig::DEFAULT_MAX_WRITE_BODY_BYTES;
        let oversize = vec![b'a'; usize::try_from(cap + 1)?];

        // The stream carries the real byte count independently of the advertised length.
        let lying =
            lying_length_json_content(Request::post("/api/v1/pages"), oversize.clone(), 100)?;
        let lying = client.clone().oneshot(lying).await?;
        assert_eq!(lying.status(), StatusCode::PAYLOAD_TOO_LARGE);
        let text = create_response_text(lying).await?;
        assert_eq!(
            primitive_content(text.as_bytes(), &["error"], "code")?,
            "body_too_large"
        );
        let max_bytes = primitive_content(text.as_bytes(), &["error"], "max_bytes")?;
        assert_eq!(kt::to_long_or_null(&max_bytes), Some(cap));

        let stream = Body::from_stream(Body::from(oversize).into_data_stream());
        let chunked = post_create(&client, stream).await?;
        assert_eq!(chunked.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(count_files(harness.root())?, before);
        Ok(())
    })
}

#[test]
fn a_control_or_bidi_char_in_folder_is_400_invalid_create_request_not_500_with_no_dangling_dirty_row()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        let before = count_files(harness.root())?;
        // NUL cannot reach a filesystem path. The create boundary also refuses a tab and a
        // directional override, even though the scanner can encounter names with controls.
        for name in ["folder_nul", "folder_tab", "folder_bidi"] {
            let post = post_create(&client, create_request_fixture(name)?).await?;
            assert_invalid_create_request(post).await?;
        }
        assert_eq!(count_files(harness.root())?, before);
        assert!(harness.index.dirty_pages.all()?.is_empty());
        Ok(())
    })
}

#[test]
fn a_folder_that_names_an_existing_file_is_400_invalid_create_request_not_503()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        let before = harness.disk_bytes("guides/deploy-guide.md")?;
        let post = post_create(&client, create_request_fixture("folder_file")?).await?;
        assert_invalid_create_request(post).await?;
        assert_eq!(harness.disk_bytes("guides/deploy-guide.md")?, before);
        Ok(())
    })
}

const CAFE_NFD: &str = "cafe\u{0301}";

#[test]
fn an_nfc_equivalent_on_disk_sibling_not_in_the_snapshot_makes_the_create_409_page_exists()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        // A writer outside Plainbase can add a different spelling after the index rebuild.
        let mut file = fs::File::create(harness.root().join(format!("{CAFE_NFD}.md")))?;
        file.write_all(b"raw sibling")?;
        close_file(file)?;

        let post = post_create(&client, create_request_fixture("nfc_sibling")?).await?;
        assert_eq!(post.status(), StatusCode::CONFLICT);
        assert_eq!(
            response_primitive(post, &["error"], "code").await?,
            "page_exists"
        );

        let mut colliding = 0;
        for entry in fs::read_dir(harness.root())? {
            if Nfc::normalize(&entry?.file_name().to_string_lossy()) == "café.md" {
                colliding += 1;
            }
        }
        assert_eq!(colliding, 1);
        Ok(())
    })
}

#[test]
fn a_json_body_with_malformed_utf_8_in_a_string_value_is_400_invalid_create_request_not_a_corrupted_page()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        let before = count_files(harness.root())?;
        let prefix = create_request_fixture("malformed_utf8_template")?
            .strip_suffix("\"}")
            .ok_or("malformed UTF-8 fixture must end with the title string")?;
        // Preserve the JSON structure and put the invalid byte inside the title string.
        let body = [prefix.as_bytes(), b"\xff\"}"].concat();
        let post = post_create(&client, body).await?;
        assert_invalid_create_request(post).await?;
        assert_eq!(count_files(harness.root())?, before);
        assert!(harness.index.dirty_pages.all()?.is_empty());
        Ok(())
    })
}

fn cafe_directories(root: &Path) -> io::Result<Vec<String>> {
    let mut dirs = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if entry.path().is_dir() && Nfc::normalize(&name) == "café" {
            dirs.push(name.into_owned());
        }
    }
    Ok(dirs)
}

#[test]
fn a_create_into_an_nfc_equivalent_existing_parent_dir_reuses_it_no_duplicate_parent_survives_rebuild()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        // Seed after rebuild so the write must resolve the parent from disk on either filesystem.
        fs::create_dir(harness.root().join(CAFE_NFD))?;
        let post = post_create(&client, create_request_fixture("nfc_parent")?).await?;
        assert_eq!(post.status(), StatusCode::CREATED);
        assert_eq!(cafe_directories(harness.root())?.len(), 1);

        harness.index.builder.rebuild()?;
        let got = get(&client, &format!("/api/v1/pages/{FIRST_ID}")).await?;
        assert_eq!(got.status(), StatusCode::OK);
        assert_eq!(
            response_primitive(got, &[], "path").await?,
            "café/in-cafe.md"
        );
        Ok(())
    })
}

#[test]
fn a_successful_create_writes_the_full_document_atomically_the_target_is_never_an_empty_file()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        let post = post_create(&client, create_request_fixture("atomic")?).await?;
        assert_eq!(post.status(), StatusCode::CREATED);
        let on_disk = harness.disk_bytes("guides/atomic.md")?;
        assert!(!on_disk.is_empty());
        assert!(kt::decode_to_string(&on_disk).contains("full content here."));
        assert_eq!(
            response_primitive(post, &[], "content_hash").await?,
            CITATIONS.content_hash(&on_disk)
        );
        Ok(())
    })
}

#[test]
fn a_post_without_application_json_is_415_unsupported_media_type_application_json_charset_works()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        let before = count_files(harness.root())?;
        let json_body = create_request_fixture("media_type")?;

        for media_type in [Some("text/plain"), None] {
            let mut request = Request::post("/api/v1/pages");
            if let Some(media_type) = media_type {
                request = request.header(header::CONTENT_TYPE, media_type);
            }
            let request = request.body(Body::from(json_body.as_bytes()))?;
            let post = client.clone().oneshot(request).await?;
            assert_eq!(post.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
            assert_eq!(
                response_primitive(post, &["error"], "code").await?,
                "unsupported_media_type"
            );
        }
        assert_eq!(count_files(harness.root())?, before);

        let request = Request::post("/api/v1/pages")
            .header(header::CONTENT_TYPE, "application/json; charset=UTF-8")
            .body(Body::from(json_body))?;
        let post = client.oneshot(request).await?;
        assert_eq!(post.status(), StatusCode::CREATED);
        Ok(())
    })
}

#[test]
fn a_create_into_a_parent_with_nfc_colliding_sibling_dirs_lands_under_the_scan_winner_and_survives_rebuild()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        fs::create_dir(harness.root().join("café"))?;
        // A folding filesystem resolves the second spelling to the directory already created.
        let _ = fs::create_dir(harness.root().join(CAFE_NFD));
        let dirs = cafe_directories(harness.root())?;
        if dirs.len() < 2 {
            eprintln!("filesystem folds the two café spellings into one directory");
            return Ok(());
        }
        let winner = dirs
            .iter()
            .min_by(|a, b| RawByteOrder::compare(a, b))
            .ok_or("missing scan winner")?;

        let post = post_create(&client, create_request_fixture("nfc_scan_winner")?).await?;
        assert_eq!(post.status(), StatusCode::CREATED);
        let new_file = "collided-parent.md";
        assert!(harness.root().join(winner).join(new_file).exists());
        assert!(
            dirs.iter()
                .filter(|dir| *dir != winner)
                .all(|dir| { !harness.root().join(dir).join(new_file).exists() })
        );

        // A page under the losing raw name would disappear when the scan excludes that subtree.
        harness.index.builder.rebuild()?;
        let got = get(&client, &format!("/api/v1/pages/{FIRST_ID}")).await?;
        assert_eq!(got.status(), StatusCode::OK);
        assert_eq!(
            response_primitive(got, &[], "path").await?,
            "café/collided-parent.md"
        );
        Ok(())
    })
}

#[test]
fn a_create_colliding_on_canonical_slug_is_409_slug_conflict_writes_nothing_and_does_not_displace_the_owner()
-> Result<(), BoxError> {
    let tree = tempfile::Builder::new()
        .prefix("plainbase-create-slug")
        .tempdir()?;
    let mut owner = fs::File::create(tree.path().join("old.md"))?;
    owner.write_all(
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/write-route-create/old.md"
        ))
        .as_bytes(),
    )?;
    close_file(owner)?;

    create_rest_test(
        tree.path(),
        WriteRestOptions::default(),
        async |client, harness| {
            let before = count_files(harness.root())?;
            let post = post_create(&client, create_request_fixture("canonical_collision")?).await?;
            assert_eq!(post.status(), StatusCode::CONFLICT);
            let text = create_response_text(post).await?;
            assert_eq!(
                primitive_content(text.as_bytes(), &["error"], "code")?,
                "slug_conflict"
            );
            assert_eq!(
                primitive_content(text.as_bytes(), &["error"], "path")?,
                "foo"
            );
            assert_eq!(count_files(harness.root())?, before);

            let owner = get(&client, "/api/v1/pages/by-path/docs/foo").await?;
            assert_eq!(owner.status(), StatusCode::OK);
            assert_eq!(response_primitive(owner, &[], "path").await?, "old.md");

            let post = post_create(&client, create_request_fixture("canonical_free")?).await?;
            assert_eq!(post.status(), StatusCode::CREATED);
            assert!(harness.root().join("bar.md").exists());
            Ok(())
        },
    )
}

#[test]
fn a_create_whose_composed_document_exceeds_the_cap_is_413_body_too_large_nothing_written()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        let before = count_files(harness.root())?;
        let cap = PlainbaseConfig::DEFAULT_MAX_WRITE_BODY_BYTES;
        let cap_usize = usize::try_from(cap)?;
        let envelope = create_request_fixture("composed_cap")?;
        let prefix = envelope
            .strip_suffix("\"}")
            .ok_or("composed cap fixture must end with the empty body string")?;
        let frontmatter = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/write-route-create/big-frontmatter.md"
        ));
        // Fill the JSON request to the limit. The larger frontmatter puts the composed bytes over it.
        let body = "x".repeat(cap_usize - envelope.len());
        let request = format!("{prefix}{body}\"}}");
        assert!(request.len() <= cap_usize);
        assert!(body.len() + frontmatter.len() > cap_usize);

        let post = post_create(&client, request).await?;
        assert_eq!(post.status(), StatusCode::PAYLOAD_TOO_LARGE);
        let text = create_response_text(post).await?;
        assert_eq!(
            primitive_content(text.as_bytes(), &["error"], "code")?,
            "body_too_large"
        );
        let max_bytes = primitive_content(text.as_bytes(), &["error"], "max_bytes")?;
        assert_eq!(kt::to_long_or_null(&max_bytes), Some(cap));
        assert_eq!(count_files(harness.root())?, before);
        Ok(())
    })
}

#[test]
fn a_create_whose_folder_segment_is_folder_yaml_is_400_invalid_create_request_nothing_created()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        let before = count_files(harness.root())?;
        // The scan skips the sidecar name at any depth, so a page under it would be invisible.
        for name in ["sidecar_top", "sidecar_nested"] {
            let post = post_create(&client, create_request_fixture(name)?).await?;
            assert_invalid_create_request(post).await?;
        }
        assert!(!harness.root().join("_folder.yaml").exists());
        assert!(!harness.root().join("a").exists());
        assert_eq!(count_files(harness.root())?, before);
        Ok(())
    })
}

fn is_case_sensitive(root: &Path) -> io::Result<bool> {
    let probe = root.join("probe");
    fs::create_dir(&probe)?;
    let case_sensitive = !root.join("PROBE").exists();
    fs::remove_dir(probe)?;
    Ok(case_sensitive)
}

#[test]
fn a_new_folder_slug_colliding_with_an_existing_folder_is_409_slug_conflict_and_keeps_the_owners_urls()
-> Result<(), BoxError> {
    let tree = tempfile::Builder::new()
        .prefix("plainbase-create-folderslug")
        .tempdir()?;
    fs::create_dir(tree.path().join("foo"))?;
    let mut old = fs::File::create(tree.path().join("foo/old.md"))?;
    old.write_all(
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/write-route-create/folder-old.md"
        ))
        .as_bytes(),
    )?;
    close_file(old)?;

    create_rest_test(
        tree.path(),
        WriteRestOptions::default(),
        async |client, harness| {
            // Only a distinct raw directory can take canonical URLs away from the existing owner.
            if is_case_sensitive(harness.root())? {
                let before = count_files(harness.root())?;
                let post =
                    post_create(&client, create_request_fixture("folder_collision")?).await?;
                assert_eq!(post.status(), StatusCode::CONFLICT);
                assert_eq!(
                    response_primitive(post, &["error"], "code").await?,
                    "slug_conflict"
                );
                assert_eq!(count_files(harness.root())?, before);

                let owner = get(&client, "/api/v1/pages/by-path/docs/foo/old").await?;
                assert_eq!(owner.status(), StatusCode::OK);
                assert_eq!(response_primitive(owner, &[], "path").await?, "foo/old.md");
            } else {
                eprintln!("filesystem resolves Foo and foo to the same directory");
            }

            let post = post_create(&client, create_request_fixture("folder_fresh")?).await?;
            assert_eq!(post.status(), StatusCode::CREATED);
            Ok(())
        },
    )
}

#[test]
fn a_create_whose_url_is_owned_by_an_existing_redirect_from_alias_is_409_slug_conflict()
-> Result<(), BoxError> {
    let tree = tempfile::Builder::new()
        .prefix("plainbase-create-alias")
        .tempdir()?;
    let mut home = fs::File::create(tree.path().join("home.md"))?;
    home.write_all(
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/write-route-create/home.md"
        ))
        .as_bytes(),
    )?;
    close_file(home)?;

    create_rest_test(
        tree.path(),
        WriteRestOptions::default(),
        async |client, harness| {
            let before = count_files(harness.root())?;
            let post = post_create(&client, create_request_fixture("alias_collision")?).await?;
            assert_eq!(post.status(), StatusCode::CONFLICT);
            assert_eq!(
                response_primitive(post, &["error"], "code").await?,
                "slug_conflict"
            );
            assert_eq!(count_files(harness.root())?, before);

            let alias = get(&client, "/api/v1/pages/by-path/docs/bar").await?;
            assert_eq!(alias.status(), StatusCode::OK);
            assert_eq!(response_primitive(alias, &[], "path").await?, "home.md");
            Ok(())
        },
    )
}

#[test]
fn a_create_whose_url_matches_a_dangling_alias_target_page_absent_is_201_not_blocked()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        // A stale alias must leave the URL creatable even before a rebuild can sweep the alias.
        harness.index.registry.register(
            &RootedPath {
                root: RootName::PRIMARY,
                path: TreePath::require("dangling")?,
            },
            &RootedPageId {
                root: RootName::PRIMARY,
                id: PageId::require("0190dead-beef-7000-8000-000000000001")?,
            },
        )?;

        let post = post_create(&client, create_request_fixture("dangling_alias")?).await?;
        assert_eq!(post.status(), StatusCode::CREATED);
        assert!(harness.root().join("dangling.md").exists());
        Ok(())
    })
}

#[test]
fn two_concurrent_creates_in_case_variant_folders_same_folder_url_different_files_yield_exactly_one_201_and_one_conflict()
-> Result<(), BoxError> {
    demo_create(async |client, harness| {
        if !is_case_sensitive(harness.root())? {
            eprintln!("filesystem resolves Foo and foo to the same directory");
            return Ok(());
        }

        let first = create_request_fixture("folder_race_0")?;
        let second = create_request_fixture("folder_race_1")?;
        let ready = Barrier::new(2);
        let race = async |body| {
            ready.wait().await;
            post_create(&client, body).await
        };
        // The files differ, so only serialization through URL publication can arbitrate the race.
        let (first, second) = tokio::join!(race(first), race(second));
        let statuses = [first?.status(), second?.status()];
        assert_eq!(
            statuses
                .iter()
                .filter(|&&status| status == StatusCode::CREATED)
                .count(),
            1
        );
        assert_eq!(
            statuses
                .iter()
                .filter(|&&status| status == StatusCode::CONFLICT)
                .count(),
            1
        );
        Ok(())
    })
}

#[cfg(test)]
mod rust_only {
    use super::{BoxError, StatusCode, create_request_fixture, demo_create, post_create};

    #[test]
    fn untyped_create_writes_a_lone_title_surrogate_as_a_question_mark() -> Result<(), BoxError> {
        demo_create(async |client, harness| {
            // Pass the literal JSON escape through the route so the composer sees the UTF-16 unit.
            let post =
                post_create(&client, create_request_fixture("untyped_lone_surrogate")?).await?;
            assert_eq!(post.status(), StatusCode::CREATED);
            let expected = include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/write-route-create/untyped-lone-surrogate.md"
            ));
            assert_eq!(harness.disk_bytes("guides/legacy.md")?, expected.as_bytes());
            Ok(())
        })
    }
}

#[cfg(test)]
mod oracle_controls {
    use plainbase_http::routes::compose_document;

    use super::okf_oracle::{HeaderError, independent_header, independent_header_type};
    use super::{BoxError, FIRST_ID};

    #[test]
    fn okf_oracle_distinguishes_the_four_negative_type_tags() -> Result<(), BoxError> {
        let fixtures = [
            (
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/okf-documents/empty-type.md"
                )),
                "tag:yaml.org,2002:str",
                Some(""),
                Some(""),
            ),
            (
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/okf-documents/null-type.md"
                )),
                "tag:yaml.org,2002:null",
                Some("null"),
                None,
            ),
            (
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/okf-documents/numeric-type.md"
                )),
                "tag:yaml.org,2002:int",
                Some("42"),
                None,
            ),
            (
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/okf-documents/list-type.md"
                )),
                "tag:yaml.org,2002:seq",
                None,
                None,
            ),
        ];
        assert_eq!(fixtures.len(), 4);
        for (input, tag, scalar, string) in fixtures {
            let header = independent_header(input.as_bytes())?;
            let node = header.get("type").expect("fixture has a type node");
            assert_eq!(node.tag(), tag);
            assert_eq!(node.scalar_value(), scalar);
            assert_eq!(header.string_value("type"), string);
            assert!(matches!(
                independent_header_type(input.as_bytes()),
                Err(HeaderError::ExpectedType)
            ));
        }
        Ok(())
    }

    #[test]
    fn okf_oracle_requires_exact_fences_and_valid_yaml() -> Result<(), BoxError> {
        let malformed = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/okf-documents/malformed.md"
        ));
        assert!(matches!(
            independent_header(malformed.as_bytes()),
            Err(HeaderError::Yaml(_))
        ));
        let dotted_closer = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/okf-documents/dotted-closer.md"
        ));
        assert!(matches!(
            independent_header(dotted_closer.as_bytes()),
            Err(HeaderError::ExactFences)
        ));
        let valid = [
            (
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/okf-documents/bom.md"
                )),
                "\u{feff}---\n",
            ),
            (
                include_str!(concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/okf-documents/crlf.md"
                )),
                "---\r\n",
            ),
        ];
        assert_eq!(valid.len(), 2);
        for (input, opener) in valid {
            assert!(input.starts_with(opener));
            assert_eq!(independent_header_type(input.as_bytes())?, "Reference");
            let mut bytes = input.as_bytes().to_vec();
            bytes.push(0xff);
            assert!(matches!(
                independent_header(&bytes),
                Err(HeaderError::InvalidUtf8(_))
            ));
        }
        Ok(())
    }

    #[test]
    fn okf_oracle_preserves_scalar_values_without_flattening_the_mapping() -> Result<(), BoxError> {
        let input = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/okf-oracle/nodes.md"
        ));
        assert!(input.contains("folded: \"Line\u{85}Break\""));
        let header = independent_header(input.as_bytes())?;
        assert_eq!(header.string_value("type"), Some("42"));
        assert_eq!(
            header.string_value("title"),
            Some("A: \"quote\" \\ café 😀\n")
        );
        assert_eq!(header.string_value("aliased"), Some("42"));
        assert_eq!(header.string_value("folded"), Some("Line Break"));
        assert_eq!(header.string_value("escaped"), Some("Line\u{85}Break"));
        assert_eq!(header.string_value("mixed"), Some("Line Break\u{85}End"));
        assert_eq!(
            header.get("implicit").map(|node| node.tag()),
            Some("tag:yaml.org,2002:int")
        );
        assert!(header.get("duplicate").is_none());
        assert!(header.get("nested_only").is_none());
        Ok(())
    }

    #[test]
    fn okf_oracle_requires_one_yaml_mapping() {
        let fixtures = [
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/okf-oracle/root-sequence.md"
            )),
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/okf-oracle/two-documents.md"
            )),
        ];
        assert_eq!(fixtures.len(), 2);
        for input in fixtures {
            assert!(matches!(
                independent_header(input.as_bytes()),
                Err(HeaderError::ExpectedMapping)
            ));
        }
    }

    fn compose_title(title: &str, kind: Option<&str>) -> Result<Vec<u8>, BoxError> {
        let utf16 = |text: &str| text.encode_utf16().collect::<Vec<_>>();
        Ok(compose_document(
            &utf16(FIRST_ID),
            &utf16(title),
            None,
            None,
            kind.map(utf16).as_deref(),
        )?)
    }

    #[test]
    fn okf_oracle_rejects_u_fffe_in_a_legacy_header() -> Result<(), BoxError> {
        let result = independent_header(&compose_title("Bad \u{fffe}", None)?);
        assert!(
            matches!(result, Err(HeaderError::NonPrintable('\u{fffe}'))),
            "{result:?}"
        );
        Ok(())
    }

    #[test]
    fn okf_oracle_rejects_u_ffff_in_a_legacy_header() -> Result<(), BoxError> {
        let result = independent_header(&compose_title("Bad \u{ffff}", None)?);
        assert!(
            matches!(result, Err(HeaderError::NonPrintable('\u{ffff}'))),
            "{result:?}"
        );
        Ok(())
    }

    #[test]
    fn okf_oracle_accepts_a_supplementary_character_in_a_typed_header() -> Result<(), BoxError> {
        let title = "Good 😀";
        let mut bytes = compose_title(title, Some("Reference"))?;
        bytes.extend_from_slice(b"\ntype: [unterminated");
        assert_eq!(independent_header_type(&bytes)?, "Reference");
        assert_eq!(
            independent_header(&bytes)?.string_value("title"),
            Some(title)
        );
        Ok(())
    }
}
