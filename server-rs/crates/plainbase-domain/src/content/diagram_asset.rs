//! Port of `server/src/main/kotlin/com/plainbase/domain/content/DiagramAsset.kt`.

use crate::content::{PercentCoding, TreePath};
use crate::root::{RootName, ServerTopLevel};

/// URL and classification rules for standalone lowercase Mermaid assets.
#[derive(Debug)]
pub struct DiagramAsset;

impl DiagramAsset {
    pub fn is_standalone(path: &TreePath) -> bool {
        path.name().ends_with(".mmd")
    }

    pub fn is_browser_addressable(path: &TreePath) -> bool {
        Self::is_standalone(path) && !path.value().contains('\\')
    }

    pub fn browser_url(root: &RootName, path: &TreePath) -> String {
        format!(
            "/{}/{}/{}",
            ServerTopLevel::BROWSE,
            root.value(),
            PercentCoding::encode_path(&path.value())
        )
    }

    pub fn source_url(root: &RootName, path: &TreePath) -> String {
        format!(
            "/{}/{}/{}",
            ServerTopLevel::ASSETS,
            root.value(),
            PercentCoding::encode_path(&path.value())
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(raw: &str) -> TreePath {
        TreePath::require(raw).unwrap()
    }

    #[test]
    fn standalone_is_a_lowercase_mmd_suffix_and_a_backslash_is_not_browser_addressable() {
        assert!(DiagramAsset::is_standalone(&path("diagrams/flow.mmd")));
        assert!(!DiagramAsset::is_standalone(&path("diagrams/flow.md")));
        assert!(!DiagramAsset::is_standalone(&path("diagrams/FLOW.MMD")));
        assert!(DiagramAsset::is_browser_addressable(&path(
            "diagrams/flow.mmd"
        )));
        assert!(!DiagramAsset::is_browser_addressable(&path("a\\b.mmd")));
        assert!(DiagramAsset::is_standalone(&path("a\\b.mmd")));
    }

    #[test]
    fn urls_use_the_server_segments_and_percent_encode_the_path() {
        let root = RootName::PRIMARY;
        assert_eq!(
            DiagramAsset::browser_url(&root, &path("diagrams/flow.mmd")),
            "/browse/docs/diagrams/flow.mmd"
        );
        assert_eq!(
            DiagramAsset::source_url(&root, &path("diagrams/flow.mmd")),
            "/assets/docs/diagrams/flow.mmd"
        );
        assert_eq!(
            DiagramAsset::browser_url(&root, &path("flow chart.mmd")),
            "/browse/docs/flow%20chart.mmd"
        );
    }
}
