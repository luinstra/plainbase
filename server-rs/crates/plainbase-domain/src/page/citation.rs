//! Port of `server/src/main/kotlin/com/plainbase/domain/page/Citation.kt`.

use crate::content::TreePath;
use crate::page::PageId;
use crate::root::RootName;

/// The frozen citation object, embedded in every page payload (PB-REST-1):
///  - `root`: the root the page lives in (per-root identity). NOT serialized: it root-qualifies the [`Citation::uri`]
///    STRING only, so the citation DTO gains no field and the frozen envelope is unchanged;
///  - `page_id`: canonical lowercase UUID text on the wire (any version; opaque identity);
///  - `heading_id`: a PB-SLUG-1 id, `None` for a page-level citation;
///  - `path`: the content-root-relative FILE path (NFC, `/`-separated, no leading `/`);
///  - `content_hash`: `sha256:` + 64 lowercase hex of the EXACT raw file bytes (pre-decode, BOM included), the same
///    value the content-addressed write check uses;
///  - `commit`: the last commit touching the file in Git mode (the page's snapshot-resident last-commit SHA); `None`
///    off Git and for an uncommitted page. The field is present from the start;
///  - [`Citation::uri`]: the citation URI grammar `plainbase://{root}/{page_id} [ "#" heading_id ] "@" ref`,
///    root-qualified. Its ref is always the `content_hash` form (git-sha refs arrive with the commit field).
///
/// Citations are ID-based and unaffected by path-based routing (owner decision: IDs for durability).
/// Pure domain code; the wire shape lives in the protocol framework.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Citation {
    pub root: RootName,
    pub page_id: PageId,
    pub heading_id: Option<String>,
    pub path: TreePath,
    pub content_hash: String,
    pub commit: Option<String>,
}

impl Citation {
    /// The citation URI: `plainbase://{root}/{page_id}["#"heading_id]"@"ref` (root-qualified). Kotlin computes it once
    /// at construction from immutable fields; here it is derived from the fields on each call, so a changed field gives
    /// the URI that Kotlin's `copy` would.
    pub fn uri(&self) -> String {
        let mut uri = format!("plainbase://{}/{}", self.root.value(), self.page_id.value());
        if let Some(heading_id) = &self.heading_id {
            uri.push('#');
            uri.push_str(heading_id);
        }
        uri.push('@');
        uri.push_str(&self.content_hash);
        uri
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "0197b1c0-5e2a-7b34-9c1d-2f6a8e4b7d01";
    const HASH: &str = "sha256:0000000000000000000000000000000000000000000000000000000000000000";

    fn citation(heading_id: Option<&str>) -> Citation {
        Citation {
            root: RootName::PRIMARY,
            page_id: PageId::require(PAGE).unwrap(),
            heading_id: heading_id.map(str::to_owned),
            path: TreePath::require("guides/setup.md").unwrap(),
            content_hash: HASH.to_owned(),
            commit: Some("0123456789abcdef0123456789abcdef01234567".to_owned()),
        }
    }

    #[test]
    fn a_page_level_citation_has_no_fragment_and_the_hash_ref() {
        assert_eq!(
            citation(None).uri(),
            format!("plainbase://docs/{PAGE}@{HASH}")
        );
    }

    #[test]
    fn a_heading_citation_puts_the_slug_between_the_id_and_the_ref() {
        assert_eq!(
            citation(Some("wiring")).uri(),
            format!("plainbase://docs/{PAGE}#wiring@{HASH}")
        );
    }

    #[test]
    fn the_commit_and_the_path_are_not_part_of_the_uri() {
        let mut other = citation(None);
        other.commit = None;
        other.path = TreePath::require("elsewhere.md").unwrap();
        assert_eq!(other.uri(), citation(None).uri());
    }
}
