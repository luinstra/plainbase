//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/dto/RestDtos.kt`.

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

/// One entry per configured root in registry order. Shape is frozen, child ordering is documented.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct TreeResponse {
    pub roots: Vec<RootTreeDto>,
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
}

fn is_true(value: &bool) -> bool {
    *value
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
    /// Plaintext summary from `_folder.yaml`, absent when missing or blank.
    pub description: Option<String>,
    pub path: String,
    /// The folder URL prefix, absent for a collision-loser subtree.
    pub url: Option<String>,
    /// Direct child pages only, never recursive descendants.
    pub page_count: usize,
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

impl From<&PageHtmlPayload> for PageHtmlResponse {
    fn from(payload: &PageHtmlPayload) -> Self {
        let page = &payload.page;
        Self {
            id: page.id.value(),
            root: page.root.value().to_owned(),
            path: page.path.value(),
            slug: page.slug.clone(),
            url: page.url(),
            title: page.title.clone(),
            html: page.html.clone(),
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
    use serde_json::Value;

    use super::*;
    use crate::rest::write_dtos::tests::{encode_dto, field};
    use crate::rest_json::tests::{encoded_tree, wire_golden};

    fn domain_node(v: &Value) -> TreeNode {
        match v["type"].as_str().unwrap() {
            "folder" => TreeNode::Folder(DomainFolder {
                name: field(v, "name"),
                title: field(v, "title"),
                description: field(v, "description"),
                path: v["path"]
                    .as_str()
                    .filter(|p| !p.is_empty())
                    .map(|p| TreePath::require(p).unwrap()),
                url: field(v, "url"),
                page_count: field(v, "page_count"),
                children: v["children"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(domain_node)
                    .collect(),
            }),
            "page" => TreeNode::Page(DomainPage {
                id: PageId::require(v["id"].as_str().unwrap()).unwrap(),
                title: field(v, "title"),
                slug: field(v, "slug"),
                path: TreePath::require(v["path"].as_str().unwrap()).unwrap(),
                url: field(v, "url"),
                status: field(v, "status"),
                updated: field(v, "updated"),
            }),
            "diagram" => TreeNode::Diagram(DomainDiagram {
                title: field(v, "title"),
                path: TreePath::require(v["path"].as_str().unwrap()).unwrap(),
                url: field(v, "url"),
                source_url: field(v, "source_url"),
            }),
            other => panic!("unknown fixture node {other}"),
        }
    }

    #[test]
    fn tree_response_matches_the_shared_wire_golden() {
        let expected = wire_golden("treeResponse");
        let v = &expected["roots"][0];
        let tree = domain_node(&v["tree"]);
        let response = TreeResponse {
            roots: vec![RootTreeDto::new(
                field(v, "root"),
                field(v, "available"),
                field(v, "editable"),
                field(v, "primary"),
                TreeNodeDto::from(&tree),
            )],
        };
        assert_eq!(encoded_tree(&response), expected);
    }

    #[test]
    fn page_html_response_matches_the_shared_wire_golden() {
        let mut expected = wire_golden("pageHtmlResponse");
        let direct: Value =
            serde_json::from_str(&encode_dto("PageHtmlResponse", &expected)).unwrap();
        assert_eq!(direct, expected);
        let c = &expected["citation"];
        let page = IndexedPage {
            id: PageId::require(expected["id"].as_str().unwrap()).unwrap(),
            root: RootName::require(expected["root"].as_str().unwrap()).unwrap(),
            path: TreePath::require(expected["path"].as_str().unwrap()).unwrap(),
            slug: field(&expected, "slug"),
            url_path: None,
            title: field(&expected, "title"),
            frontmatter: Frontmatter::empty(),
            materialized: true,
            markdown: String::new(),
            content_hash: field(&expected, "content_hash"),
            commit: field(&expected, "commit"),
            html: field(&expected, "html"),
            headings: expected["headings"]
                .as_array()
                .unwrap()
                .iter()
                .map(|h| Heading {
                    id: field(h, "id"),
                    level: field(h, "level"),
                    text: field(h, "text"),
                    byte_start: None,
                    byte_end: None,
                })
                .collect(),
            links: Vec::new(),
            sections: Vec::new(),
        };
        let citation = Citation {
            root: page.root.clone(),
            page_id: PageId::require(c["page_id"].as_str().unwrap()).unwrap(),
            heading_id: field(c, "heading_id"),
            path: TreePath::require(c["path"].as_str().unwrap()).unwrap(),
            content_hash: field(c, "content_hash"),
            commit: field(c, "commit"),
        };
        let mut payload = PageHtmlPayload {
            page: Arc::new(page),
            citation,
        };
        // The direct DTO fixture sets URI independently; a domain citation always includes its heading.
        expected["citation"]["uri"] = Value::String(
            expected["citation"]["uri"]
                .as_str()
                .unwrap()
                .replace('@', "#shadowed@"),
        );
        assert_eq!(encoded_tree(&PageHtmlResponse::from(&payload)), expected);
        Arc::make_mut(&mut payload.page).url_path = Some(TreePath::require("guides/ä b").unwrap());
        assert_eq!(
            PageHtmlResponse::from(&payload).url.as_deref(),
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
        // Response DTOs are emit-only; the differential corpus checks these encodings against the JVM.
    }

    #[test]
    fn discussion_tree_setting_is_optional_default_omitted_and_false_round_trips() {
        assert_discussion_encoding();
    }

    #[test]
    fn tree_discussion_false_round_trips_and_default_true_stays_omitted_in_native() {
        assert_discussion_encoding();
    }

    #[test]
    fn direct_tree_encoding_also_preserves_the_polymorphic_root() {
        let expected = wire_golden("treeResponse");
        let actual: Value = serde_json::from_str(&encode_dto("TreeResponse", &expected)).unwrap();
        assert_eq!(actual, expected);
    }
}
