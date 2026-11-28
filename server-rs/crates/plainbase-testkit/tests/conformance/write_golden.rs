//! Port of `WriteGoldenTest.kt`.
//!
//! The frozen write envelopes are compared as parsed JSON with hashes recomputed over the
//! fixture bytes. The writable tree is a private copy, and raw fidelity is checked on disk.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;

use axum::{Router, body::Body, response::Response};
use http::{Method, Request, StatusCode, header};
use plainbase_domain::{
    content::TreePath,
    kt::decode_to_string,
    page::PageId,
    repository::{IdMapRepository, RetirementRepository, Supersession},
    root::{
        AbsenceProof, AcceptedSource, BindingRef, HistoryMode, RootName, RootedPageId, RootedPath,
    },
    service::CitationFactory,
};
use plainbase_fs::close_file;
use plainbase_http::routes::created_identity;
use plainbase_protocol::{JsonText, JsonTree};
use plainbase_testkit::{with_temp_tree, write_page};
use tower::ServiceExt;

use super::rest_golden::{field, object, primitive_content, request, response_json};
use crate::support::ids::TestIdProvider;
use crate::support::liveness::{REQUEST_DEADLINE, request_watchdog, runtime};
use crate::support::rest::BoxError;
use crate::support::rest_module::rest_module_client;
use crate::support::rest_multiroot::{
    MultiRootRestHarness, MultiRootRestOptions, finish_rest_fixture, test_root,
};
use crate::support::rest_write::{WriteRestHarness, WriteRestOptions};

const DEMO_DOCS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../fixtures/demo-docs");
const DEPLOY_GUIDE: &str = "guides/deploy-guide.md";
const DEPLOY_GUIDE_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
const CREATED_ID: &str = "01900000-0000-7000-8000-000000000001";
const CITATIONS: CitationFactory = CitationFactory;

macro_rules! fixture {
    ($name:literal) => {
        include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/write-golden/",
            $name
        ))
    };
}

struct Inputs {
    create: [[String; 2]; 2],
    put_suffixes: [String; 3],
    collision: [String; 2],
    written_location: [String; 2],
    special: [String; 2],
    slugged: String,
    raw: [(String, Vec<u8>, String); 2],
}

fn inputs() -> Result<Inputs, BoxError> {
    let mut input: serde_json::Value = serde_json::from_str(fixture!("inputs.json"))?;
    // Fixed-size arrays reject missing or extra fixture entries.
    Ok(Inputs {
        create: serde_json::from_value(input["create"].take())?,
        put_suffixes: serde_json::from_value(input["put_suffixes"].take())?,
        collision: serde_json::from_value(input["collision"].take())?,
        written_location: serde_json::from_value(input["written_location"].take())?,
        special: serde_json::from_value(input["special"].take())?,
        slugged: serde_json::from_value(input["slugged"].take())?,
        raw: serde_json::from_value(input["raw"].take())?,
    })
}

fn rooted_path(path: &str) -> Result<RootedPath, BoxError> {
    Ok(RootedPath {
        root: RootName::PRIMARY,
        path: TreePath::require(path)?,
    })
}

fn bind(
    id_map: &dyn IdMapRepository,
    path: &str,
    id: &str,
    materialized: bool,
) -> Result<(), BoxError> {
    id_map.bind(
        &rooted_path(path)?,
        PageId::require(id)?,
        materialized,
        &Supersession::none(),
    )?;
    Ok(())
}

fn seed(id_map: &dyn IdMapRepository) -> Result<(), BoxError> {
    bind(id_map, DEPLOY_GUIDE, DEPLOY_GUIDE_ID, false)
}

fn with_write_rest(
    root: &Path,
    seed: impl FnOnce(&dyn IdMapRepository) -> Result<(), BoxError>,
    options: WriteRestOptions<'_>,
    block: impl AsyncFnOnce(Router, &WriteRestHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    let (harness, parts) = WriteRestHarness::new(root, seed, options)?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let client = rest_module_client(parts)?;
        runtime().block_on(block(client, &harness))
    }));
    // The runtime joins request work first, including when an assertion unwinds.
    finish_rest_fixture(outcome, [harness.close()])
}

fn demo_write(
    block: impl AsyncFnOnce(Router, &WriteRestHarness) -> Result<(), BoxError>,
) -> Result<(), BoxError> {
    with_write_rest(
        Path::new(DEMO_DOCS),
        seed,
        WriteRestOptions::default(),
        block,
    )
}

fn etag(hash: &str) -> String {
    format!("\"{hash}\"")
}

async fn put(client: &Router, id: &str, tag: &str, bytes: Vec<u8>) -> Result<Response, BoxError> {
    let request = Request::put(format!("/api/v1/pages/{id}"))
        .header(header::IF_MATCH, tag)
        .header(header::CONTENT_TYPE, "text/markdown")
        .body(Body::from(bytes))?;
    Ok(request_watchdog(client.clone().oneshot(request), REQUEST_DEADLINE).await??)
}

async fn tree(response: Response) -> Result<JsonTree, BoxError> {
    let parsed = request_watchdog(response_json(response), REQUEST_DEADLINE).await??;
    object(&parsed)?;
    Ok(parsed)
}

fn golden(source: &str, substitutions: &[(&str, &str)]) -> Result<JsonTree, BoxError> {
    fn replace(value: &mut JsonTree, substitutions: &[(&str, &str)]) {
        match value {
            JsonTree::Object(fields) => {
                for field in fields.values_mut() {
                    replace(field, substitutions);
                }
            }
            JsonTree::String(text) => {
                // Interpolate decoded values so quotes, backslashes and line breaks stay in the string.
                for (name, replacement) in substitutions {
                    if text
                        .0
                        .iter()
                        .copied()
                        .eq(format!("{{{{{name}}}}}").encode_utf16())
                    {
                        *text = JsonText::from(*replacement);
                    }
                }
            }
            JsonTree::Array(_) | JsonTree::Literal(_) | JsonTree::Null => {}
        }
    }

    let mut expected = JsonTree::parse(source)?;
    replace(&mut expected, substitutions);
    Ok(expected)
}

#[test]
pub fn write_put_ok_json_a_200_written_is_exactly_content_hash_commit_null_warning_absent()
-> Result<(), BoxError> {
    let [suffix, _, _] = inputs()?.put_suffixes;
    demo_write(async |client, harness| {
        let original = harness.disk_bytes(DEPLOY_GUIDE)?;
        let edited = [original.as_slice(), suffix.as_bytes()].concat();
        let hash = CITATIONS.content_hash(&edited);
        let response = put(
            &client,
            DEPLOY_GUIDE_ID,
            &etag(&CITATIONS.content_hash(&original)),
            edited,
        )
        .await?;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            tree(response).await?,
            golden(fixture!("write-put-ok.json"), &[("content_hash", &hash)])?
        );
        Ok(())
    })
}

fn create_golden(
    [body, composed]: [String; 2],
    expected: &str,
    expected_url: &str,
) -> Result<(), BoxError> {
    with_write_rest(
        Path::new(DEMO_DOCS),
        |_| Ok(()),
        WriteRestOptions {
            id_provider: Some(Arc::new(TestIdProvider::default())),
            ..WriteRestOptions::default()
        },
        async |client, harness| {
            let request = Request::post("/api/v1/pages")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body))?;
            let response = request_watchdog(client.oneshot(request), REQUEST_DEADLINE).await??;
            assert_eq!(response.status(), StatusCode::CREATED);
            let hash = CITATIONS.content_hash(composed.as_bytes());
            assert_eq!(
                tree(response).await?,
                golden(expected, &[("content_hash", &hash)])?
            );

            // The indexed URL is the authority for the identity returned to a client.
            let snapshot = harness.index.builder.current();
            let page = RootedPageId {
                root: RootName::PRIMARY,
                id: PageId::require(CREATED_ID)?,
            };
            assert_eq!(
                snapshot
                    .page_at(&page)
                    .and_then(|page| page.url())
                    .as_deref(),
                Some(expected_url)
            );
            Ok(())
        },
    )
}

#[test]
pub fn write_post_ok_json_a_201_create_returns_id_url_content_hash_commit_null_warning_absent()
-> Result<(), BoxError> {
    let [create, _] = inputs()?.create;
    create_golden(
        create,
        fixture!("write-post-ok.json"),
        "/docs/guides/golden-create",
    )
}

#[test]
pub fn write_post_ok_unicode_json_a_201_creates_url_is_the_slugified_url_path_not_the_raw_on_disk_path()
-> Result<(), BoxError> {
    let [_, create] = inputs()?.create;
    // The slug override makes café-ω.md on disk, while the published URL percent-encodes the slug.
    create_golden(
        create,
        fixture!("write-post-ok-unicode.json"),
        "/docs/guides/caf%C3%A9-%CF%89",
    )
}

#[test]
pub fn the_201_identity_falls_back_to_the_p_root_id_permalink_for_a_path_space_loser_no_fabricated_docs_raw_path()
-> Result<(), BoxError> {
    let [winner, loser] = inputs()?.collision;
    let winner_id = "0190aaaa-bbbb-7ccc-8ddd-0000000000d1";
    let loser_id = "0190aaaa-bbbb-7ccc-8ddd-0000000000d2";
    with_temp_tree(
        |root| {
            write_page(root, "a b.md", &winner)?;
            Ok(write_page(root, "a-b.md", &loser)?)
        },
        |root| {
            with_write_rest(
                root,
                |id_map| {
                    bind(id_map, "a b.md", winner_id, true)?;
                    bind(id_map, "a-b.md", loser_id, true)
                },
                WriteRestOptions::default(),
                async |_, harness| {
                    let loser = PageId::require(loser_id)?;
                    let snapshot = harness.index.builder.current();
                    // Both names slugify to a-b. The space sorts before the hyphen by raw byte, so
                    // only the winner has a canonical URL, and the loser needs its rooted permalink.
                    let page = RootedPageId {
                        root: RootName::PRIMARY,
                        id: loser,
                    };
                    assert_eq!(snapshot.page_at(&page).and_then(|page| page.url()), None);
                    let identity = created_identity(&rooted_path("a-b.md")?, loser, &snapshot);
                    assert_eq!(identity.id, loser);
                    assert_eq!(identity.url, format!("/p/docs/{loser_id}"));
                    Ok(())
                },
            )
        },
    )
}

#[test]
pub fn the_201_resolves_by_the_written_location_so_a_bare_id_held_by_another_root_can_never_leak_its_url()
-> Result<(), BoxError> {
    let [ours, theirs] = inputs()?.written_location;
    let minted = PageId::require("0190aaaa-bbbb-7ccc-8ddd-0000000000e1")?;
    let main = tempfile::Builder::new()
        .prefix("plainbase-award-main")
        .tempdir()?;
    let extra = tempfile::Builder::new()
        .prefix("plainbase-award-extra")
        .tempdir()?;
    write_page(main.path(), "guides/ours.md", &ours)?;
    write_page(extra.path(), "notes/theirs.md", &theirs)?;
    let mut harness = MultiRootRestHarness::new(vec![
        test_root("docs", main.path(), true, HistoryMode::Off)?,
        test_root("extra", extra.path(), true, HistoryMode::Off)?,
    ])?;
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        harness.boot(MultiRootRestOptions::default())?;
        let snapshot = harness.builder().current();
        let ours = rooted_path("guides/ours.md")?;
        let other_claim = RootedPageId {
            root: RootName::require("extra")?,
            id: minted,
        };
        // An ID can have a legal claimant in another root; only the written location identifies these bytes.
        assert!(
            snapshot.page_at(&other_claim).is_some(),
            "the minted id lives in the other root's page"
        );
        let identity = created_identity(&ours, minted, &snapshot);
        assert_eq!(
            identity.id,
            snapshot
                .by_path()
                .get(&ours)
                .ok_or("missing written location")?
                .id
        );
        assert_eq!(identity.url, "/docs/guides/ours");
        Ok(())
    }));
    finish_rest_fixture(outcome, [harness.close()])
}

async fn content_changed(
    client: &Router,
    id: &str,
    path: &str,
    original: &[u8],
    landed: Vec<u8>,
    lost_suffix: &str,
) -> Result<(), BoxError> {
    let tag = etag(&CITATIONS.content_hash(original));
    let content = decode_to_string(&landed);
    let hash = CITATIONS.content_hash(&landed);
    assert_eq!(
        put(client, id, &tag, landed).await?.status(),
        StatusCode::OK
    );

    let drift = put(
        client,
        id,
        &tag,
        [original, lost_suffix.as_bytes()].concat(),
    )
    .await?;
    assert_eq!(drift.status(), StatusCode::CONFLICT);
    // The current content is the exact landed text and its hash is over the landed bytes.
    assert_eq!(
        tree(drift).await?,
        golden(
            fixture!("write-conflict-content-changed.json"),
            &[
                ("current_content", &content),
                ("current_hash", &hash),
                ("current_path", path),
            ]
        )?
    );
    Ok(())
}

#[test]
pub fn write_conflict_content_changed_json_a_409_drift_carries_reason_current_structural()
-> Result<(), BoxError> {
    let [_, landed_suffix, lost_suffix] = inputs()?.put_suffixes;
    demo_write(async |client, harness| {
        let original = harness.disk_bytes(DEPLOY_GUIDE)?;
        let landed = [original.as_slice(), landed_suffix.as_bytes()].concat();
        content_changed(
            &client,
            DEPLOY_GUIDE_ID,
            DEPLOY_GUIDE,
            &original,
            landed,
            &lost_suffix,
        )
        .await
    })
}

#[test]
pub fn write_conflict_content_changed_json_a_current_content_with_quotes_and_backslashes_round_trips()
-> Result<(), BoxError> {
    let inputs = inputs()?;
    let [original, landed] = inputs.special;
    let [_, _, lost_suffix] = inputs.put_suffixes;
    let id = "0190aaaa-bbbb-7ccc-8ddd-0000000000c1";
    // These bytes would break interpolation performed before parsing the JSON golden.
    with_temp_tree(
        |root| Ok(write_page(root, "special.md", &original)?),
        |root| {
            with_write_rest(
                root,
                |id_map| bind(id_map, "special.md", id, true),
                WriteRestOptions::default(),
                async |client, _| {
                    content_changed(
                        &client,
                        id,
                        "special.md",
                        original.as_bytes(),
                        landed.into_bytes(),
                        &lost_suffix,
                    )
                    .await
                },
            )
        },
    )
}

#[test]
pub fn write_conflict_page_deleted_json_a_409_page_deleted_a_proven_absence_has_current_all_null()
-> Result<(), BoxError> {
    demo_write(async |client, harness| {
        let original = harness.disk_bytes(DEPLOY_GUIDE)?;
        let tag = etag(&CITATIONS.content_hash(&original));
        fs::remove_file(harness.root().join(DEPLOY_GUIDE))?;
        let retirements = &harness.index.retirements;
        let root = RootName::PRIMARY;
        // A missing file alone leaves the binding live. An accepted proof earns the frozen deletion response.
        let proof = AbsenceProof::accepted(
            root.clone(),
            AcceptedSource::Operator,
            retirements.observation(&root)?,
            retirements.binding_epoch(&root)?,
            [BindingRef {
                path: TreePath::require(DEPLOY_GUIDE)?,
                id: PageId::require(DEPLOY_GUIDE_ID)?,
            }]
            .into_iter()
            .collect(),
        )?;
        // No scan ran, and the operator proof needs no inferred witness.
        retirements.apply_proofs(&[proof], &HashSet::new(), &HashSet::new, &[])?;
        let response = put(&client, DEPLOY_GUIDE_ID, &tag, original).await?;
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert_eq!(
            tree(response).await?,
            golden(fixture!("write-conflict-page-deleted.json"), &[])?
        );
        Ok(())
    })
}

#[test]
pub fn write_unsupported_slug_json_a_422_slug_change_is_code_field_no_reason_key()
-> Result<(), BoxError> {
    let original = inputs()?.slugged;
    let id = "0190aaaa-bbbb-7ccc-8ddd-000000000099";
    with_temp_tree(
        |root| Ok(write_page(root, "slugged.md", &original)?),
        |root| {
            with_write_rest(
                root,
                |id_map| bind(id_map, "slugged.md", id, true),
                WriteRestOptions::default(),
                async |client, _| {
                    let tag = etag(&CITATIONS.content_hash(original.as_bytes()));
                    let reslug = original.replace("slug: original-slug", "slug: new-slug");
                    let response = put(&client, id, &tag, reslug.into_bytes()).await?;
                    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
                    assert_eq!(
                        tree(response).await?,
                        golden(fixture!("write-unsupported-slug.json"), &[])?
                    );
                    Ok(())
                },
            )
        },
    )
}

#[test]
pub fn adversarial_raw_fidelity_a_bom_file_and_an_invalid_utf_8_file_round_trip_get_put_byte_identically()
-> Result<(), BoxError> {
    let cases = [
        ("0190aaaa-bbbb-7ccc-8ddd-0000000000a1", "bom.md"),
        ("0190aaaa-bbbb-7ccc-8ddd-0000000000a2", "bad.md"),
    ];
    let originals = inputs()?
        .raw
        .map(|(prefix, bytes, tail)| [prefix.as_bytes(), &bytes, tail.as_bytes()].concat());
    with_temp_tree(
        |root| {
            for ((_, name), original) in cases.into_iter().zip(&originals) {
                let mut file = File::create(root.join(name))?;
                file.write_all(original).and(close_file(file))?;
            }
            Ok(())
        },
        |root| {
            with_write_rest(
                root,
                |id_map| {
                    for (id, name) in cases {
                        bind(id_map, name, id, true)?;
                    }
                    Ok(())
                },
                WriteRestOptions::default(),
                async |client, harness| {
                    for ((id, name), original) in cases.into_iter().zip(&originals) {
                        let got =
                            request(&client, Method::GET, &format!("/api/v1/pages/{id}")).await?;
                        assert_eq!(got.status(), StatusCode::OK);
                        let tag = got
                            .headers()
                            .get(header::ETAG)
                            .map(http::HeaderValue::to_str)
                            .transpose()?;
                        let hash = CITATIONS.content_hash(original);
                        assert_eq!(tag, Some(etag(&hash).as_str()));
                        let response =
                            put(&client, id, tag.ok_or("missing ETag")?, original.clone()).await?;
                        assert_eq!(response.status(), StatusCode::OK);
                        // Decode only the response envelope. JSON could never carry these exact source bytes.
                        assert_eq!(&harness.disk_bytes(name)?, original);
                        assert_eq!(
                            primitive_content(field(&tree(response).await?, "content_hash")?)?,
                            hash
                        );
                    }
                    Ok(())
                },
            )
        },
    )
}
