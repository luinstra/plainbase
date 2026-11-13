//! Port of `server/src/main/kotlin/com/plainbase/frameworks/sqldelight/TreePathColumnAdapter.kt`.

use plainbase_domain::content::{TreePath, TreePathError};

/// Repository TEXT stores the canonical NFC, slash-joined TreePath value. Decoding reruns validation
/// so a corrupt row cannot leak an invalid path into the domain. No reflection is needed.
pub struct TreePathColumnAdapter;

impl TreePathColumnAdapter {
    // hazard 4: TreePath applies the domain's Kotlin-compatible NFC normalization on decode.
    // hazard 11: Kotlin throws on corrupt paths; SqlDelightPageCheckpointRepository.kt:23-30 contains
    // them as a warning and empty checkpoint. Other callers were not traced; an uncaught request-path
    // failure reaches KtorServer.kt:605-614 as internal_error, or PlainbaseMcpServer.kt:346-356 as
    // MCP internal. Keep the typed error for the caller that owns that decision.
    pub fn decode(database_value: &str) -> Result<TreePath, TreePathError> {
        TreePath::require(database_value)
    }

    pub fn encode(value: &TreePath) -> String {
        value.value()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_paths_decode_through_validation_and_encode_as_canonical_nfc() {
        let path = TreePathColumnAdapter::decode("cafe\u{301}/notes.md").unwrap();
        assert_eq!(TreePathColumnAdapter::encode(&path), "caf\u{e9}/notes.md");
        assert_eq!(
            TreePathColumnAdapter::decode(&TreePathColumnAdapter::encode(&path)).unwrap(),
            path,
        );
        for invalid in ["", "/notes.md", "a/../b", "a//b", "a/", "a\0b"] {
            assert_eq!(
                TreePathColumnAdapter::decode(invalid),
                Err(TreePathError::InvalidPath(invalid.to_owned())),
            );
        }
        let path = TreePathColumnAdapter::decode("a\nb/\t.md").unwrap();
        assert_eq!(TreePathColumnAdapter::encode(&path), "a\nb/\t.md");
    }
}
