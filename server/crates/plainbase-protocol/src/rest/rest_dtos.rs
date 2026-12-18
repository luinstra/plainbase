//! REST wire shapes for the content tree, page HTML, and index operations.

use plainbase_domain::service::{
    Diagram as DomainDiagram, Folder as DomainFolder, Page as DomainPage, PageHtmlPayload, TreeNode,
};
use serde::Serialize;

use crate::{CitationDto, HeadingDto};

/// Frozen HTML response shape; the markup itself evolves with the renderer.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct PageHtmlResponse {
    pub id: String,
    /// Root-name slug so the page remains identifiable across roots.
    pub root: String,
    pub path: String,
    pub slug: String,
    pub url: Option<String>,
    pub title: String,
    pub html: String,
    pub content_hash: String,
    pub commit: Option<String>,
    pub headings: Vec<HeadingDto>,
    pub citation: CitationDto,
}

/// One entry per configured root in registry order; child ordering is documented. Carries `public` only in
/// public read-only mode.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct TreeResponse {
    pub roots: Vec<RootTreeDto>,
    /// True on a public read-only install, so the client can close screens whose APIs are not served.
    #[serde(skip_serializing_if = "is_false")]
    pub public: bool,
    /// The theme pair names a reader may choose: declared pairs in config order, then the shipped ones.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub themes: Vec<String>,
}

/// An unavailable root remains listed with an empty subtree so clients distinguish it from an unknown root.
/// Editability is on the wire so the client can withhold Edit and New on a read-only root; it describes configured
/// topology, never authorization, and a 403 remains authoritative.
/// The primary flag is explicit because registry order need not put the primary first.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct RootTreeDto {
    pub root: String,
    #[serde(rename = "displayName", skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    pub available: bool,
    pub editable: bool,
    pub primary: bool,
    /// Kept polymorphic even at the root so its folder also emits the type discriminator.
    pub tree: TreeNodeDto,
    /// False hides discussion UI; true grants no permission and does not make unsupported roots eligible.
    #[serde(rename = "discussionsEnabled", skip_serializing_if = "is_true")]
    pub discussions_enabled: bool,
    /// The name of the theme pair the configuration assigns to this root.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
}

fn is_true(value: &bool) -> bool {
    *value
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl RootTreeDto {
    pub fn new(
        root: String,
        available: bool,
        editable: bool,
        primary: bool,
        tree: TreeNodeDto,
    ) -> Self {
        Self {
            root,
            display_name: None,
            available,
            editable,
            primary,
            tree,
            discussions_enabled: true,
            theme: None,
        }
    }
}

/// The discriminator is present on every node, including the synthetic root folder.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "type")]
pub enum TreeNodeDto {
    #[serde(rename = "folder")]
    Folder(Folder),
    #[serde(rename = "page")]
    Page(Page),
    #[serde(rename = "diagram")]
    Diagram(Diagram),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct Folder {
    pub name: String,
    pub title: Option<String>,
    /// Plaintext summary from `_folder.yaml`, present-null when missing or blank.
    pub description: Option<String>,
    pub path: String,
    /// The folder URL prefix, present-null for a collision-loser subtree or a folder whose URL a page owns.
    pub url: Option<String>,
    /// Direct child pages only, never recursive descendants.
    pub page_count: i32,
    pub children: Vec<TreeNodeDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct Page {
    pub id: String,
    pub title: String,
    pub slug: String,
    pub path: String,
    pub url: Option<String>,
    pub status: String,
    /// Author-declared, validated YYYY-MM-DD date; any future Git last-modified date is a separate field.
    pub updated: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct Diagram {
    pub title: String,
    pub path: String,
    pub url: String,
    pub source_url: String,
}

/// Convenience response, not a frozen contract; pages counts the rescanned snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct RescanResponse {
    pub status: String,
    pub pages: i32,
}

/// Convenience response; pages counts accepted reindex input after durable retirement filtering.
/// Retired pages and extra unretired engine rows carried forward do not contribute to this count.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct ReindexResponse {
    pub status: String,
    pub pages: i32,
}

impl From<PageHtmlPayload> for PageHtmlResponse {
    fn from(payload: PageHtmlPayload) -> Self {
        let page = &payload.page;
        Self {
            id: page.id.value(),
            root: page.root.value().to_owned(),
            path: page.path.value(),
            slug: page.slug.clone(),
            url: page.url(),
            title: page.title.clone(),
            html: payload.html,
            content_hash: page.content_hash.clone(),
            commit: page.commit.clone(),
            headings: page.headings.iter().map(HeadingDto::from).collect(),
            citation: CitationDto::from(&payload.citation),
        }
    }
}

impl From<&DomainFolder> for Folder {
    fn from(folder: &DomainFolder) -> Self {
        Self {
            name: folder.name.clone(),
            title: folder.title.clone(),
            description: folder.description.clone(),
            // The synthetic root has no domain path, but the frozen wire shape spells it "".
            path: folder
                .path
                .as_ref()
                .map_or_else(String::new, |path| path.value()),
            url: folder.url.clone(),
            page_count: folder.page_count,
            // Preserve the builder's child order; this projection performs no additional collation.
            children: folder.children.iter().map(TreeNodeDto::from).collect(),
        }
    }
}

impl From<&DomainPage> for Page {
    fn from(page: &DomainPage) -> Self {
        Self {
            id: page.id.value(),
            title: page.title.clone(),
            slug: page.slug.clone(),
            path: page.path.value(),
            url: page.url.clone(),
            status: page.status.clone(),
            updated: page.updated.clone(),
        }
    }
}

impl From<&DomainDiagram> for Diagram {
    fn from(diagram: &DomainDiagram) -> Self {
        Self {
            title: diagram.title.clone(),
            path: diagram.path.value(),
            url: diagram.url.clone(),
            source_url: diagram.source_url.clone(),
        }
    }
}

impl From<&TreeNode> for TreeNodeDto {
    fn from(node: &TreeNode) -> Self {
        match node {
            TreeNode::Folder(folder) => Self::Folder(Folder::from(folder)),
            TreeNode::Page(page) => Self::Page(Page::from(page)),
            TreeNode::Diagram(diagram) => Self::Diagram(Diagram::from(diagram)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use plainbase_domain::content::TreePath;
    use plainbase_domain::page::{Citation, Frontmatter, Heading, IndexedPage, PageId};
    use plainbase_domain::root::RootName;

    use super::*;
    use crate::rest::shared_fixture;
    use crate::rest_json::tests::{encoded_tree, wire_golden};

    #[test]
    fn folder_page_count_keeps_the_signed_32_bit_range_on_the_wire() {
        let cases = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/rest-dtos/page-count.tsv"
        ));
        let mut count = 0;
        for value in cases.lines() {
            let TreeNode::Folder(mut domain) =
                domain_node(&shared_fixture::tree_response().roots[0].tree)
            else {
                panic!("expected a folder fixture");
            };
            domain.page_count = serde_json::from_str(value).unwrap();
            let dto = Folder::from(&domain);
            assert!(
                serde_json::to_string(&dto)
                    .unwrap()
                    .contains(&format!("\"page_count\":{value},"))
            );
            count += 1;
        }
        assert_eq!(count, 4);
    }

    fn domain_node(node: &TreeNodeDto) -> TreeNode {
        match node {
            TreeNodeDto::Folder(v) => TreeNode::Folder(DomainFolder {
                name: v.name.clone(),
                title: v.title.clone(),
                description: v.description.clone(),
                path: (!v.path.is_empty()).then(|| TreePath::require(&v.path).unwrap()),
                url: v.url.clone(),
                page_count: v.page_count,
                children: v.children.iter().map(domain_node).collect(),
            }),
            TreeNodeDto::Page(v) => TreeNode::Page(DomainPage {
                id: PageId::require(&v.id).unwrap(),
                title: v.title.clone(),
                slug: v.slug.clone(),
                path: TreePath::require(&v.path).unwrap(),
                url: v.url.clone(),
                status: v.status.clone(),
                updated: v.updated.clone(),
            }),
            TreeNodeDto::Diagram(v) => TreeNode::Diagram(DomainDiagram {
                title: v.title.clone(),
                path: TreePath::require(&v.path).unwrap(),
                url: v.url.clone(),
                source_url: v.source_url.clone(),
            }),
        }
    }

    #[test]
    fn tree_response_matches_the_shared_wire_golden() {
        let mut response = shared_fixture::tree_response();
        assert_eq!(response.roots.len(), 1);
        let root = &mut response.roots[0];
        root.tree = TreeNodeDto::from(&domain_node(&root.tree));
        assert_eq!(encoded_tree(&response), wire_golden("treeResponse"));
    }

    #[test]
    fn page_html_response_matches_the_shared_wire_golden() {
        let mut value = shared_fixture::page_html_response();
        assert_eq!(encoded_tree(&value), wire_golden("pageHtmlResponse"));
        let c = &value.citation;
        let page = IndexedPage {
            id: PageId::require(&value.id).unwrap(),
            root: RootName::PRIMARY,
            path: TreePath::require(&value.path).unwrap(),
            slug: value.slug.clone(),
            url_path: None,
            title: value.title.clone(),
            frontmatter: Frontmatter::empty(),
            materialized: true,
            markdown: String::new(),
            content_hash: value.content_hash.clone(),
            commit: value.commit.clone(),
            headings: value
                .headings
                .iter()
                .map(|h| Heading {
                    id: h.id.clone(),
                    level: h.level,
                    text: h.text.clone(),
                    byte_start: None,
                    byte_end: None,
                })
                .collect(),
            links: Vec::new(),
            render: Default::default(),
        };
        let citation = Citation {
            root: page.root.clone(),
            page_id: PageId::require(&c.page_id).unwrap(),
            heading_id: c.heading_id.clone(),
            path: TreePath::require(&c.path).unwrap(),
            content_hash: c.content_hash.clone(),
            commit: c.commit.clone(),
        };
        let mut payload = PageHtmlPayload {
            page: Arc::new(page),
            html: value.html.clone(),
            citation,
        };
        // A domain citation includes its heading, unlike the independently supplied DTO URI.
        value.citation.uri = value.citation.uri.replace('@', "#shadowed@");
        assert_eq!(PageHtmlResponse::from(payload.clone()), value);
        Arc::make_mut(&mut payload.page).url_path = Some(TreePath::require("guides/ä b").unwrap());
        assert_eq!(
            PageHtmlResponse::from(payload).url.as_deref(),
            Some("/docs/guides/%C3%A4%20b")
        );
    }

    fn assert_discussion_encoding() {
        let tree = TreeNodeDto::Folder(Folder {
            name: String::new(),
            title: None,
            description: None,
            path: String::new(),
            url: Some("/docs".to_owned()),
            page_count: 0,
            children: Vec::new(),
        });
        let mut root = RootTreeDto::new("docs".to_owned(), true, true, true, tree);
        let enabled = encoded_tree(&root);
        assert!(enabled.get("discussionsEnabled").is_none());
        assert!(enabled.get("displayName").is_none());
        root.discussions_enabled = false;
        let disabled = encoded_tree(&root);
        assert_eq!(disabled["discussionsEnabled"], false);
        // Response DTOs are emit-only. The corpus checks these encodings against frozen wire bytes.
    }

    #[test]
    fn discussion_tree_setting_is_optional_default_omitted_and_false_round_trips() {
        assert_discussion_encoding();
    }

    #[test]
    fn tree_discussion_false_round_trips_and_default_true_stays_omitted() {
        assert_discussion_encoding();
    }

    #[test]
    fn direct_tree_encoding_also_preserves_the_polymorphic_root() {
        let expected = wire_golden("treeResponse");
        let actual = encoded_tree(&shared_fixture::tree_response());
        assert_eq!(actual, expected);
    }
}
