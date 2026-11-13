//! Port of `server/src/main/kotlin/com/plainbase/frameworks/objectstore/MirrorKeyFunnel.kt`.

use std::path::{Component, Path, PathBuf};

use plainbase_domain::{content::TreePath, kt};
use plainbase_fs::{GlobPathError, IgnoreRules};

/// The shared, stateless bucket-key eligibility decision for hydrate, poll and delete diffs.
/// Callers own skip diagnostics. Dot entries hide tooling state, including `.git` and `.plainbase`;
/// `_folder.yaml` sidecars remain eligible so they can be hydrated and swept.
#[derive(Debug)]
pub struct MirrorKeyFunnel;

impl MirrorKeyFunnel {
    /// Rejects escapes before ignore checks, then constructs the NFC-normalized content path.
    /// Invalid host paths retain their typed error for the content store's poll/boot catch.
    #[must_use = "eligibility must be checked before writing a mirror key"]
    pub fn eligible(
        raw_relative: &str,
        mirror_root: &Path,
        ignore_rules: &IgnoreRules,
    ) -> Result<Option<TreePath>, GlobPathError> {
        if Self::escapes_root(raw_relative, mirror_root)? {
            return Ok(None);
        }
        let mut prefix = String::new();
        for segment in raw_relative.split('/') {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(segment);
            if segment.is_empty() || ignore_rules.is_ignored(segment, &prefix)? {
                return Ok(None);
            }
        }
        Ok(TreePath::of(raw_relative))
    }

    /// Lexical containment without accessing the filesystem: the mirror target need not exist yet.
    /// Backslashes and drive/device forms are rejected on every host, since POSIX TreePath accepts
    /// some single segments that would escape a Windows mirror.
    #[must_use = "containment must be checked before resolving a mirror key"]
    pub fn escapes_root(raw_relative: &str, mirror_root: &Path) -> Result<bool, GlobPathError> {
        if raw_relative.contains('\\') {
            return Ok(true);
        }
        for segment in raw_relative.split('/') {
            let mut chars = segment.chars();
            if let Some(first) = chars.next()
                && first.len_utf16() == 1
                && chars.next() == Some(':')
            {
                // The JVM indexes UTF-16 chars, so a supplementary letter cannot be a drive prefix.
                // Compare the five letter categories through the pinned JVM Unicode tables;
                // Rust's alphabetic predicate includes additional categories and newer characters.
                let category = kt::character_get_type(first);
                if ['A', 'a', '\u{1c5}', '\u{2b0}', '中']
                    .into_iter()
                    .any(|letter| kt::character_get_type(letter) == category)
                {
                    return Ok(true);
                }
            }
        }
        if raw_relative.contains('\0') {
            return Err(GlobPathError::Nul {
                path: raw_relative.to_owned(),
            });
        }
        let mut normalized = PathBuf::new();
        for component in mirror_root.join(raw_relative).components() {
            match component {
                Component::CurDir => {}
                Component::ParentDir => {
                    if normalized.file_name().is_some_and(|name| name != "..") {
                        normalized.pop();
                    } else if !normalized.has_root() {
                        normalized.push("..");
                    }
                }
                component => normalized.push(component.as_os_str()),
            }
        }
        // Only the resolved target is normalized on the JVM. Keep dots in the supplied root
        // instead of letting Path::starts_with silently discard them.
        let root = mirror_root.as_os_str().as_encoded_bytes();
        let target = normalized.as_os_str().as_encoded_bytes();
        if root.is_empty() {
            return Ok(!target.is_empty());
        }
        if root.starts_with(b"/") != target.starts_with(b"/") {
            return Ok(true);
        }
        let mut target_parts = target
            .split(|byte| *byte == b'/')
            .filter(|part| !part.is_empty());
        Ok(root
            .split(|byte| *byte == b'/')
            .filter(|part| !part.is_empty())
            .any(|part| target_parts.next() != Some(part)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::S3WireKey;
    use serde::Deserialize;

    #[derive(Debug, Deserialize)]
    struct WireCase {
        group: String,
        wire: String,
        raw: String,
        path: Option<String>,
    }

    fn check_group(group: &str, count: usize) {
        let cases: Vec<WireCase> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/mirror-funnel/wire.json"
        )))
        .unwrap();
        assert_eq!(cases.len(), 17);
        let root = tempfile::tempdir().unwrap();
        let mut seen = 0;
        for case in cases.iter().filter(|case| case.group == group) {
            seen += 1;
            let decoded = S3WireKey::decode(&case.wire).unwrap();
            assert_eq!(decoded, case.raw);
            let actual =
                MirrorKeyFunnel::eligible(&decoded, root.path(), &IgnoreRules::default()).unwrap();
            assert_eq!(
                actual.as_ref().map(TreePath::value),
                case.path,
                "{}",
                case.wire
            );
            if group == "escape" {
                assert!(MirrorKeyFunnel::escapes_root(&decoded, root.path()).unwrap());
            } else if group == "control" {
                assert!(!MirrorKeyFunnel::escapes_root(&decoded, root.path()).unwrap());
            }
        }
        assert_eq!(seen, count);
    }

    #[test]
    fn an_encoded_slash_and_a_space_decode_to_the_raw_path_and_parse_as_a_valid_tree_path() {
        check_group("slash", 1);
    }

    #[test]
    fn the_sp1_hostile_key_corpus_ampersand_dollar_plus_utf_8_percent_bytes_decodes_and_parses() {
        check_group("hostile", 4);
    }

    #[test]
    fn an_nfd_named_key_decodes_raw_then_tree_path_nfc_normalizes_it_p4_raw_name_preservation_upstream()
     {
        check_group("nfd", 1);
    }

    #[test]
    fn a_dot_prefixed_segment_is_ineligible_skipped_by_the_funnel_never_admitted() {
        check_group("dot", 3);
    }

    #[test]
    fn a_key_that_does_not_parse_as_a_valid_tree_path_traversal_empty_segment_is_ineligible() {
        check_group("invalid", 3);
    }

    #[test]
    fn a_sandbox_escape_key_backslash_drive_letter_traversal_is_rejected_on_any_platform() {
        check_group("escape", 4);
        check_group("control", 1);
    }

    fn unhex(text: &str) -> String {
        if text == "-" {
            return String::new();
        }
        String::from_utf8(
            text.as_bytes()
                .as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
                .collect(),
        )
        .unwrap()
    }

    #[test]
    fn lexical_containment_and_utf16_drive_checks_match_the_jvm() {
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/mirror-funnel/lexical.tsv"
        ));
        let mut count = 0;
        for line in corpus.lines().filter(|line| !line.starts_with('#')) {
            count += 1;
            let columns: Vec<_> = line.split('\t').collect();
            let root = unhex(columns[0]);
            let raw = unhex(columns[1]);
            let result = MirrorKeyFunnel::escapes_root(&raw, Path::new(&root))
                .map(|escape| escape.to_string())
                .unwrap_or_else(|_| "error".to_owned());
            assert_eq!(result, columns[2], "root {root:?}, raw {raw:?}");
        }
        assert_eq!(count, 30);
    }

    #[test]
    fn ignore_rules_check_each_prefix_and_folder_sidecars_remain_eligible() {
        let dir = tempfile::tempdir().unwrap();
        let rules =
            IgnoreRules::new(vec!["blocked".to_owned(), "docs/private".to_owned()]).unwrap();
        assert_eq!(
            MirrorKeyFunnel::eligible("blocked/file.md", dir.path(), &rules).unwrap(),
            None
        );
        assert_eq!(
            MirrorKeyFunnel::eligible("docs/private/file.md", dir.path(), &rules).unwrap(),
            None
        );
        let sidecar = "docs/_folder.yaml";
        assert_eq!(
            MirrorKeyFunnel::eligible(sidecar, dir.path(), &rules).unwrap(),
            TreePath::of(sidecar)
        );
        // A host path error is not an ordinary ineligible key; callers retain the poll/boot failure.
        assert!(MirrorKeyFunnel::eligible("nul\0.md", dir.path(), &rules).is_err());
    }
}
