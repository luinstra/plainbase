//! Port of `server/src/main/kotlin/com/plainbase/frameworks/protocol/RestDtos.kt`.
//!
//! The domain-to-DTO mappings here are the only place the page domain types meet the wire shapes.

use plainbase_domain::page::{Citation, Frontmatter, FrontmatterValue, Heading};
use plainbase_domain::service::PagePayload;
use serde::Serialize;
use serde_json::{Map, Value};

/// The citation wire shape (frozen).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct CitationDto {
    pub page_id: String,
    pub heading_id: Option<String>,
    pub path: String,
    pub content_hash: String,
    pub commit: Option<String>,
    pub uri: String,
}

/// `GET /api/v1/pages/{id}` and `by-path/{path}` wire shape (frozen, identical for both).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PageResponse {
    pub id: String,
    /// The page's root-name slug, an additive amendment for multi-root.
    pub root: String,
    pub path: String,
    pub slug: String,
    pub url: Option<String>,
    pub title: String,
    pub markdown: String,
    // Order matters: clients see the keys in insertion order, which the `preserve_order` feature keeps.
    pub frontmatter: Map<String, Value>,
    pub content_hash: String,
    pub id_materialized: bool,
    pub commit: Option<String>,
    pub citation: CitationDto,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct HeadingDto {
    pub id: String,
    pub level: i32,
    pub text: String,
}

/// Kotlin `PagePayload.toDto()`.
impl From<&PagePayload> for PageResponse {
    fn from(payload: &PagePayload) -> Self {
        let page = &payload.page;
        Self {
            id: page.id.value(),
            root: page.root.value().to_owned(),
            path: page.path.value(),
            slug: page.slug.clone(),
            url: page.url(),
            title: page.title.clone(),
            markdown: page.markdown.clone(),
            frontmatter: to_json_object(&page.frontmatter, page.materialized),
            content_hash: page.content_hash.clone(),
            id_materialized: page.materialized,
            // The page's snapshot-resident last commit; null off Git.
            commit: page.commit.clone(),
            citation: CitationDto::from(&payload.citation),
        }
    }
}

/// Kotlin `Citation.toDto()`.
impl From<&Citation> for CitationDto {
    fn from(citation: &Citation) -> Self {
        Self {
            page_id: citation.page_id.value(),
            heading_id: citation.heading_id.clone(),
            path: citation.path.value(),
            content_hash: citation.content_hash.clone(),
            commit: citation.commit.clone(),
            uri: citation.uri(),
        }
    }
}

/// Kotlin `Heading.toDto()`.
impl From<&Heading> for HeadingDto {
    fn from(heading: &Heading) -> Self {
        Self {
            id: heading.id.clone(),
            level: heading.level,
            text: heading.text.clone(),
        }
    }
}

/// Kotlin `Frontmatter.toJsonObject(idMaterialized)`: a scalar becomes a JSON string and a list a JSON array of
/// strings. An `id` key is left out unless the id is materialized in the file.
// Order matters: the IndexMap iteration and the `preserve_order` Map keep the frontmatter's order on the wire.
pub fn to_json_object(frontmatter: &Frontmatter, id_materialized: bool) -> Map<String, Value> {
    frontmatter
        .values
        .iter()
        .filter(|(key, _)| id_materialized || key.as_str() != "id")
        .map(|(key, value)| {
            let value = match value {
                FrontmatterValue::Scalar(scalar) => Value::String(scalar.value.clone()),
                FrontmatterValue::StringList(list) => {
                    Value::Array(list.values.iter().cloned().map(Value::String).collect())
                }
            };
            (key.clone(), value)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use indexmap::IndexMap;
    use plainbase_domain::page::{Scalar, StringList};

    use super::*;
    use crate::rest_json::tests::{encoded_tree, jvm_response, wire_golden};

    const PAGE_1: &str = "01970000-0000-7000-8000-000000000001";
    const HASH_A: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    #[test]
    fn page_response_matches_the_shared_wire_golden() {
        let mut frontmatter = Map::new();
        frontmatter.insert("title".to_owned(), Value::from("Deploy Guide"));
        frontmatter.insert("tags".to_owned(), Value::from(vec!["ops", "deploy"]));
        let value = PageResponse {
            id: PAGE_1.to_owned(),
            root: "docs".to_owned(),
            path: "guides/deploy-guide.md".to_owned(),
            slug: "deploy-guide".to_owned(),
            url: None,
            title: "Deploy Guide".to_owned(),
            markdown: "# Deploy Guide\n\nShip it.\n".to_owned(),
            frontmatter,
            content_hash: HASH_A.to_owned(),
            id_materialized: true,
            commit: None,
            citation: CitationDto {
                page_id: PAGE_1.to_owned(),
                heading_id: None,
                path: "guides/deploy-guide.md".to_owned(),
                content_hash: HASH_A.to_owned(),
                commit: None,
                uri: format!("plainbase://docs/{PAGE_1}@{HASH_A}"),
            },
        };
        assert_eq!(encoded_tree(&value), wire_golden("pageResponse"));
    }

    // Not in the Kotlin suite: the frontmatter object keeps key order and drops an unmaterialized `id`, against the
    // JVM mapping's own output.
    #[test]
    fn the_frontmatter_object_matches_the_jvm_mapping_bytes() {
        let esc = "q\"b\\s/\u{8}\u{c}\n\r\t\0\u{1f} é 編 😀 \u{7f}\u{2028}";
        let scalar = |value: &str| {
            FrontmatterValue::Scalar(Scalar {
                value: value.to_owned(),
            })
        };
        let list = |values: &[&str]| {
            FrontmatterValue::StringList(StringList {
                values: values.iter().map(|v| (*v).to_owned()).collect(),
            })
        };
        let frontmatter = Frontmatter {
            values: IndexMap::from([
                ("title".to_owned(), scalar("T")),
                (
                    "id".to_owned(),
                    scalar("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a"),
                ),
                ("tags".to_owned(), list(&["a", esc])),
                ("none".to_owned(), list(&[])),
            ]),
        };
        for (materialized, case) in [
            (true, "map.frontmatter.materialized"),
            (false, "map.frontmatter.unmaterialized"),
        ] {
            assert_eq!(
                serde_json::to_string(&to_json_object(&frontmatter, materialized)).unwrap(),
                jvm_response(case)
            );
        }
    }
}
