//! Port of `server/src/main/kotlin/com/plainbase/domain/service/CitationFactory.kt`.

use sha2::{Digest, Sha256};

use crate::page::{Citation, IndexedPage};

/// Owns the one `content_hash` definition (frozen: `sha256:` + 64 lowercase hex over the EXACT raw file bytes, pre-decode,
/// BOM included, the same value the compare-and-swap write check keys on) and the `page_level` convenience the page read
/// path uses. Citation assembly is wider than this type: `SearchService` builds heading-level citations directly from
/// snapshot data, and the URI grammar lives on `Citation` itself, so every construction derives the same frozen `uri`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CitationFactory;

impl CitationFactory {
    /// The frozen content-hash form over `raw_bytes`: `sha256:` + 64 lowercase hex.
    pub fn content_hash(&self, raw_bytes: &[u8]) -> String {
        let hex: String = Sha256::digest(raw_bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        format!("sha256:{hex}")
    }

    /// A page-level citation (`heading_id` is `None`). `commit` rides the snapshot: the page's last commit in Git
    /// mode, `None` off Git.
    pub fn page_level(&self, page: &IndexedPage, content_hash: &str) -> Citation {
        Citation {
            root: page.root.clone(),
            page_id: page.id,
            heading_id: None,
            path: page.path.clone(),
            content_hash: content_hash.to_owned(),
            commit: page.commit.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::TreePath;
    use crate::page::{Frontmatter, PageId};
    use crate::root::RootName;

    // Not in the Kotlin suite. The REST page payloads pin this citation (`RestGoldenTest`, `HistoryCitationTest`,
    // `SnapshotCoherenceTest`, `RestApiNativeTest`): no heading id, the page's own commit, and the hash argument.
    // The page's `content_hash` differs from the argument here, so a port that read the page's field would fail.
    #[test]
    fn page_level_copies_the_page_identity_and_commit_and_takes_the_hash_argument() {
        let page = IndexedPage {
            id: PageId::require("0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a").expect("valid page id"),
            root: RootName::require("extra").expect("valid root"),
            path: TreePath::require("guides/deploy.md").expect("valid path"),
            slug: "deploy".to_owned(),
            url_path: None,
            title: "Deploy".to_owned(),
            frontmatter: Frontmatter::empty(),
            materialized: false,
            markdown: String::new(),
            content_hash: format!("sha256:{}", "a".repeat(64)),
            commit: Some("abc1234".to_owned()),
            html: String::new(),
            headings: Vec::new(),
            links: Vec::new(),
            sections: Vec::new(),
        };
        let hash = format!("sha256:{}", "b".repeat(64));
        let citation = CitationFactory.page_level(&page, &hash);
        assert_eq!(
            citation,
            Citation {
                root: page.root.clone(),
                page_id: page.id,
                heading_id: None,
                path: page.path.clone(),
                content_hash: hash.clone(),
                commit: Some("abc1234".to_owned()),
            }
        );
        assert_eq!(
            citation.uri(),
            format!("plainbase://extra/0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a@{hash}")
        );
        let off_git = IndexedPage {
            commit: None,
            ..page
        };
        assert_eq!(CitationFactory.page_level(&off_git, &hash).commit, None);
    }

    // Not in the Kotlin suite. The expected value is `shasum -a 256` over the 12 bytes EF BB BF, `# Title`, CR, LF
    // (a UTF-8 BOM, the heading and CRLF). The hash covers the raw bytes, BOM included.
    #[test]
    fn content_hash_is_sha256_hex_of_the_raw_bytes_bom_included() {
        assert_eq!(
            CitationFactory.content_hash(b"\xEF\xBB\xBF# Title\r\n"),
            "sha256:1f88f4857f1cd351ad9a947bed414f68747b610f2e66fc95599d7924c712de56"
        );
    }
}
