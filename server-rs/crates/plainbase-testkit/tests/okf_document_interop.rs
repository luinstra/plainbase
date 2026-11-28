//! Port of `server/src/test/kotlin/com/plainbase/frameworks/ktor/OkfDocumentInteropTest.kt`.
//!
//! The original interoperability fixtures exercise reader admission and raw save alongside an
//! independent YAML oracle. Format validity is distinct from reader projection, reserved roles,
//! link health, and whole-directory certification. The negative oracle fixtures exercise
//! acceptance of author-owned source. Producer validation is a separate contract.

use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

use axum::body::Body;
use http::{Request, StatusCode, header};
use plainbase_domain::content::TreePath;
use plainbase_domain::page::{Detection, FrontmatterBlock, FrontmatterParser};
use plainbase_domain::repository::Supersession;
use plainbase_domain::root::{RootName, RootedPath};
use plainbase_domain::service::{CitationFactory, IdProvider};
use plainbase_fs::close_file;
use plainbase_markdown::FrontmatterReader;
use tower::ServiceExt;

pub mod support;
use support::ids::TestIdProvider;
use support::okf_oracle::{HeaderError, independent_header, independent_header_type};
use support::rest::BoxError;
use support::rest_module::rest_module_client;
use support::rest_write::{WriteRestOptions, write_rest_test};

pub const CITATIONS: CitationFactory = CitationFactory;
const AUTHOR_BODY_EDIT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/okf-documents/author-body-edit.txt"
));

#[derive(Debug)]
pub struct FixtureCase {
    pub name: &'static str,
    pub expected_type: Option<&'static str>,
    bytes: &'static [u8],
}

macro_rules! fixture {
    ($name:literal, $expected_type:expr) => {
        FixtureCase {
            name: $name,
            expected_type: $expected_type,
            // Keep the authored BOM and line endings for the raw-save and content-hash checks.
            bytes: include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/fixtures/okf-documents/",
                $name
            ))
            .as_bytes(),
        }
    };
}

pub const CASES: [FixtureCase; 16] = [
    fixture!("minimal.md", Some("Reference")), // Type-only LF concept, optional families absent.
    fixture!("crlf.md", Some("Reference")),    // Authored CRLF interoperates without rewriting.
    fixture!("bom.md", Some("Reference")),     // Raw save preserves the UTF-8 BOM.
    // An unknown type, nested metadata, and a broken link leave the format valid.
    fixture!("rich.md", Some("Operational Note")),
    fixture!("malformed.md", None), // Invalid YAML is still author-owned source.
    fixture!("missing-type.md", None),
    fixture!("empty-type.md", None),
    fixture!("null-type.md", None),
    fixture!("numeric-type.md", None),
    fixture!("list-type.md", None),
    // Legacy detection accepts a dotted closing fence. The oracle requires exact fences.
    fixture!("dotted-closer.md", None),
    fixture!("index.md", None), // Headerless listing has no concept header.
    fixture!("root-index.md", None), // Root-only version exception to the concept format.
    fixture!("legacy-section.md", None), // Title-bearing legacy landing uses a different format.
    fixture!("log.md", None),   // Headerless history has no frontmatter type.
    fixture!("typed-log.md", Some("History")), // Ordinary concept filename with log-like content.
];

pub fn fixture_bytes(name: &str) -> io::Result<&'static [u8]> {
    CASES
        .iter()
        .find(|case| case.name == name)
        .map(|case| case.bytes)
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("missing OKF fixture {name}"),
            )
        })
}

fn assert_oracle(case: &FixtureCase) -> Result<(), BoxError> {
    let FixtureCase {
        name,
        expected_type,
        bytes,
    } = *case;
    if let Some(kind) = expected_type {
        assert_eq!(independent_header_type(bytes)?, kind);
        return Ok(());
    }
    match name {
        "malformed.md" => assert!(matches!(
            independent_header(bytes),
            Err(HeaderError::Yaml(_))
        )),
        "index.md" | "log.md" | "dotted-closer.md" => {
            let error = independent_header(bytes).expect_err("expected an exact-fence refusal");
            assert!(matches!(error, HeaderError::ExactFences));
            assert_eq!(error.to_string(), "Expected exact frontmatter fences");
        }
        _ => {
            // Only classify a missing, empty, or non-string type after the mapping parses.
            let document = independent_header(bytes)?;
            let type_node = document.get("type");
            match name {
                "missing-type.md" => {
                    assert!(type_node.is_none());
                    assert_eq!(document.string_value("title"), Some("Legacy"));
                }
                "root-index.md" => assert!(type_node.is_none()),
                "legacy-section.md" => {
                    assert!(type_node.is_none());
                    assert_eq!(document.string_value("title"), Some("Guides"));
                }
                "empty-type.md" => {
                    let node = type_node.ok_or("missing empty type node")?;
                    assert_eq!(node.tag(), "tag:yaml.org,2002:str");
                    assert_eq!(node.scalar_value(), Some(""));
                }
                "null-type.md" => {
                    let node = type_node.ok_or("missing null type node")?;
                    assert_eq!(node.tag(), "tag:yaml.org,2002:null");
                    assert!(node.scalar_value().is_some());
                }
                "numeric-type.md" => {
                    let node = type_node.ok_or("missing numeric type node")?;
                    assert_eq!(node.tag(), "tag:yaml.org,2002:int");
                    assert!(node.scalar_value().is_some());
                }
                "list-type.md" => {
                    let node = type_node.ok_or("missing list type node")?;
                    assert_eq!(node.tag(), "tag:yaml.org,2002:seq");
                    assert!(node.scalar_value().is_none());
                }
                _ => return Err(format!("Unclassified negative fixture: {name}").into()),
            }
            assert_eq!(
                document.string_value("type"),
                (name == "empty-type.md").then_some("")
            );
            let error = independent_header_type(bytes).expect_err("expected a type refusal");
            assert!(matches!(error, HeaderError::ExpectedType));
            assert_eq!(error.to_string(), "Expected nonempty string type");
        }
    }
    Ok(())
}

fn write_source(root: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let mut source = File::create(root.join(name))?;
    let written = source.write_all(bytes);
    let closed = close_file(source);
    written?;
    closed
}

fn preserves_authoritative_bytes(case: &FixtureCase) -> Result<(), BoxError> {
    let FixtureCase {
        name,
        expected_type,
        bytes,
    } = *case;
    if name == "crlf.md" {
        assert!(bytes.starts_with(b"---\r\n"));
        assert!(
            !std::str::from_utf8(bytes)?
                .replace("\r\n", "")
                .contains('\n')
        );
    }
    if name == "bom.md" {
        assert!(bytes.starts_with(b"\xEF\xBB\xBF"));
    }
    assert_oracle(case)?;

    let projection = FrontmatterReader.parse(bytes);
    if let Some(kind) = expected_type {
        assert_eq!(projection.scalar("type"), Some(kind));
    }
    if name == "rich.md" {
        assert_eq!(projection.scalar("title"), Some("Recovery notes"));
        assert!(!projection.values.contains_key("by"));
        assert!(!projection.values.contains_key("nested"));
    }
    if name == "dotted-closer.md" {
        assert!(matches!(
            FrontmatterBlock::detect(bytes),
            Detection::Present(_)
        ));
        assert_eq!(projection.scalar("type"), Some("Reference"));
    }
    if name == "root-index.md" {
        assert_eq!(
            independent_header(bytes)?.string_value("okf_version"),
            Some("0.2")
        );
    }

    let root = tempfile::Builder::new().prefix("okf-interop").tempdir()?;
    let id = TestIdProvider::default().next();
    write_source(root.path(), name, bytes)?;

    write_rest_test(
        root.path(),
        |id_map| {
            id_map.bind(
                &RootedPath {
                    root: RootName::PRIMARY,
                    path: TreePath::require(name)?,
                },
                id,
                false,
                &Supersession::none(),
            )?;
            Ok(())
        },
        WriteRestOptions::default(),
        rest_module_client,
        async |client, harness| {
            let path = format!("/api/v1/pages/{}", id.value());
            let response = client
                .clone()
                .oneshot(Request::get(&path).body(Body::empty())?)
                .await?;
            assert_eq!(response.status(), StatusCode::OK);
            let etag = response.headers().get(header::ETAG).ok_or("missing ETag")?;
            assert_eq!(etag, &format!("\"{}\"", CITATIONS.content_hash(bytes)));

            // The raw edit appends LF and leaves every authored byte before it intact.
            let edited = [bytes, AUTHOR_BODY_EDIT.as_bytes()].concat();
            let request = Request::put(&path)
                .header(header::IF_MATCH, etag)
                .header(header::CONTENT_TYPE, "text/markdown")
                .body(Body::from(edited.clone()))?;
            let saved = client.oneshot(request).await?;
            assert_eq!(saved.status(), StatusCode::OK);
            assert_eq!(harness.disk_bytes(name)?, edited);
            Ok(())
        },
    )
}

macro_rules! interop_cases {
    ($($index:literal => $test:ident),+ $(,)?) => {
        const _: [usize; CASES.len()] = [$($index),+];
        $(
            #[test]
            fn $test() -> Result<(), BoxError> {
                preserves_authoritative_bytes(&CASES[$index])
            }
        )+
    };
}

interop_cases! {
    0 => minimal_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role,
    1 => crlf_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role,
    2 => bom_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role,
    3 => rich_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role,
    4 => malformed_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role,
    5 => missing_type_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role,
    6 => empty_type_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role,
    7 => null_type_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role,
    8 => numeric_type_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role,
    9 => list_type_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role,
    10 => dotted_closer_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role,
    11 => index_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role,
    12 => root_index_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role,
    13 => legacy_section_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role,
    14 => log_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role,
    15 => typed_log_md_preserves_authoritative_bytes_through_reader_admission_and_raw_save_regardless_of_format_role,
}

#[test]
fn raw_author_saves_can_add_and_remove_type_without_changing_honored_identity_or_nested_metadata()
-> Result<(), BoxError> {
    let id = TestIdProvider::default().next();
    let authored = std::str::from_utf8(fixture_bytes("rich.md")?)?.replacen(
        "---\n",
        &format!("---\nid: {}\n", id.value()),
        1,
    );
    let root = tempfile::Builder::new().prefix("okf-raw-type").tempdir()?;
    write_source(root.path(), "rich.md", authored.as_bytes())?;

    // The first rebuild must discover the authored identity without a seeded binding.
    write_rest_test(
        root.path(),
        |_| Ok(()),
        WriteRestOptions::default(),
        rest_module_client,
        async |client, harness| {
            let path = format!("/api/v1/pages/{}", id.value());
            for edit in [authored.replace("type: Operational Note\n", ""), authored] {
                let got = client
                    .clone()
                    .oneshot(Request::get(&path).body(Body::empty())?)
                    .await?;
                assert_eq!(got.status(), StatusCode::OK);
                let request = Request::put(&path)
                    .header(
                        header::IF_MATCH,
                        got.headers().get(header::ETAG).ok_or("missing ETag")?,
                    )
                    .header(header::CONTENT_TYPE, "text/markdown")
                    .body(Body::from(edit.as_bytes().to_vec()))?;
                let saved = client.clone().oneshot(request).await?;
                assert_eq!(saved.status(), StatusCode::OK);
                assert_eq!(harness.disk_bytes("rich.md")?, edit.as_bytes());
            }
            Ok(())
        },
    )
}
