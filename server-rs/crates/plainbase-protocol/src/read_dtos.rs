//! The frozen agent-read wire shapes for `validate_links` (`GET /api/v1/pages/{id}/validate-links`) and
//! `get_page_metadata` (`GET /api/v1/pages/{id}/metadata`). `read_file` adds no shape here: it is an operation name for
//! the existing `read_page` operation (`GET /api/v1/pages/{id}`, whose `PageResponse` carries the verbatim on-disk
//! file, frontmatter included, in its `markdown` field).

use plainbase_domain::page::IndexedPage;
use plainbase_domain::service::{BrokenLink, LinkReport};
use serde::Serialize;

use crate::HeadingDto;

/// `GET /api/v1/pages/{id}/validate-links`: the page's broken links and anchors (frozen).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct ValidateLinksResponse {
    pub broken: Vec<BrokenLinkDto>,
}

/// One broken link or anchor on the page, mapped from the domain without re-listing its reason vocabulary.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct BrokenLinkDto {
    pub page: String,
    pub target: String,
    pub text: String,
    pub reason: String,
}

/// `GET /api/v1/pages/{id}/metadata`: the server-derived metadata projection (frozen).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct PageMetadataResponse {
    pub id: String,
    /// The page's root-name slug, an additive amendment for multi-root.
    pub root: String,
    pub path: String,
    pub url: Option<String>,
    pub permalink: String,
    pub content_hash: String,
    pub commit: Option<String>,
    pub title: String,
    pub headings: Vec<HeadingDto>,
}

impl From<&LinkReport> for ValidateLinksResponse {
    fn from(report: &LinkReport) -> Self {
        Self {
            broken: report.broken.iter().map(BrokenLinkDto::from).collect(),
        }
    }
}

/// Use the bare page path, even when broken links come from the same relative path in two roots.
impl From<&BrokenLink> for BrokenLinkDto {
    fn from(link: &BrokenLink) -> Self {
        Self {
            page: link.page.path.value(),
            target: link.target.clone(),
            text: link.text.clone(),
            reason: link.reason.wire_value().to_owned(),
        }
    }
}

impl From<&IndexedPage> for PageMetadataResponse {
    fn from(page: &IndexedPage) -> Self {
        Self {
            id: page.id.value(),
            root: page.root.value().to_owned(),
            path: page.path.value(),
            url: page.url(),
            permalink: page.permalink(),
            content_hash: page.content_hash.clone(),
            commit: page.commit.clone(),
            title: page.title.clone(),
            headings: page.headings.iter().map(HeadingDto::from).collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use plainbase_domain::content::TreePath;
    use plainbase_domain::page::{Frontmatter, Heading, PageId};
    use plainbase_domain::root::{RootName, RootedPath};
    use plainbase_domain::service::BrokenLinkReason;

    use super::*;
    use crate::rest_json::tests::frozen_wire_bytes;

    const PAGE: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
    const ZERO_HASH: &str =
        "sha256:0000000000000000000000000000000000000000000000000000000000000000";

    fn heading(id: &str, level: i32, text: &str) -> HeadingDto {
        HeadingDto {
            id: id.to_owned(),
            level,
            text: text.to_owned(),
        }
    }

    // Check the exact wire bytes for the encode-only response DTOs.
    #[test]
    fn the_pb_read_2_response_dtos_encode_decode_round_trip_through_rest_json() {
        let validate_links = ValidateLinksResponse {
            broken: vec![
                BrokenLinkDto {
                    page: "guides/a.md".to_owned(),
                    target: "./gone.md".to_owned(),
                    text: "gone".to_owned(),
                    reason: "broken_missing".to_owned(),
                },
                BrokenLinkDto {
                    page: "guides/a.md".to_owned(),
                    target: "#nope".to_owned(),
                    text: "top".to_owned(),
                    reason: "broken_anchor".to_owned(),
                },
            ],
        };
        assert_eq!(
            serde_json::to_string(&validate_links).unwrap(),
            frozen_wire_bytes("native.validateLinks")
        );
        let metadata = PageMetadataResponse {
            id: PAGE.to_owned(),
            root: "docs".to_owned(),
            path: "guides/a.md".to_owned(),
            url: Some("/docs/guides/a".to_owned()),
            permalink: format!("/p/docs/{PAGE}"),
            content_hash: ZERO_HASH.to_owned(),
            commit: None,
            title: "A".to_owned(),
            headings: vec![heading("intro", 1, "Intro")],
        };
        assert_eq!(
            serde_json::to_string(&metadata).unwrap(),
            frozen_wire_bytes("native.pageMetadata")
        );
    }

    // The mappings cover the rooted permalink, the percent-encoded URL, a collision loser's null URL, and the bare
    // page path of a broken link.
    #[test]
    fn the_metadata_and_link_report_mappings_project_the_domain_fields() {
        let path = TreePath::require("guides/a.md").unwrap();
        let mut page = IndexedPage {
            id: PageId::require(PAGE).unwrap(),
            root: RootName::require("archive").unwrap(),
            path: path.clone(),
            slug: "a".to_owned(),
            url_path: Some(TreePath::require("guides/ä b").unwrap()),
            title: "A".to_owned(),
            frontmatter: Frontmatter::empty(),
            materialized: true,
            markdown: "# A\n".to_owned(),
            content_hash: ZERO_HASH.to_owned(),
            commit: Some("abc123".to_owned()),
            headings: vec![Heading {
                id: "a".to_owned(),
                level: 1,
                text: "A".to_owned(),
                byte_start: Some(0),
                byte_end: Some(3),
            }],
            links: Vec::new(),
            render: Default::default(),
        };
        assert_eq!(
            PageMetadataResponse::from(&page),
            PageMetadataResponse {
                id: PAGE.to_owned(),
                root: "archive".to_owned(),
                path: "guides/a.md".to_owned(),
                url: Some("/archive/guides/%C3%A4%20b".to_owned()),
                permalink: format!("/p/archive/{PAGE}"),
                content_hash: ZERO_HASH.to_owned(),
                commit: Some("abc123".to_owned()),
                title: "A".to_owned(),
                headings: vec![heading("a", 1, "A")],
            }
        );
        page.url_path = None;
        assert_eq!(PageMetadataResponse::from(&page).url, None);

        let report = LinkReport {
            broken: vec![BrokenLink {
                page: RootedPath {
                    root: RootName::require("archive").unwrap(),
                    path,
                },
                target: "#nope".to_owned(),
                text: "top".to_owned(),
                reason: BrokenLinkReason::UnknownAnchor,
            }],
        };
        assert_eq!(
            ValidateLinksResponse::from(&report),
            ValidateLinksResponse {
                broken: vec![BrokenLinkDto {
                    page: "guides/a.md".to_owned(),
                    target: "#nope".to_owned(),
                    text: "top".to_owned(),
                    reason: "broken_anchor".to_owned(),
                }],
            }
        );
    }
}
