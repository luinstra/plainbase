//! Port of `server/src/main/kotlin/com/plainbase/frameworks/filesystem/IgnoreRules.kt`.

use crate::{GlobError, GlobPathError, JdkGlob};

/// Decides which directory entries a content scan skips.
///
/// Dot-prefixed entries are tooling state, not published docs. This intentionally includes .git,
/// the Git layer's own directory. Configured content.ignore globs additionally match the
/// content-root-relative, slash-joined path.
#[derive(Debug, Clone, Default)]
pub struct IgnoreRules {
    matchers: Vec<JdkGlob>,
}

impl IgnoreRules {
    /// Compiles every glob eagerly, as the Kotlin constructor does.
    pub fn new(ignore_globs: Vec<String>) -> Result<Self, GlobError> {
        Ok(Self {
            matchers: ignore_globs
                .iter()
                .map(|glob| JdkGlob::new(glob))
                .collect::<Result<_, _>>()?,
        })
    }

    /// Whether a child named `name` at the content-relative `relative_path` is excluded.
    pub fn is_ignored(&self, name: &str, relative_path: &str) -> Result<bool, GlobPathError> {
        if name.starts_with('.') {
            tracing::debug!("Ignoring dot-prefixed entry: {relative_path}");
            return Ok(true);
        }
        if self.is_glob_ignored(relative_path)? {
            tracing::debug!("Ignoring entry matching content.ignore glob: {relative_path}");
            return Ok(true);
        }
        Ok(false)
    }

    /// The configured legacy glob half, excluding the always-hidden dot-entry rule.
    // hazard 11: Kotlin Path.of may throw InvalidPathException. FileWatcher.kt:190 closes and
    // rethrows construction failures; its per-event catch at :393 logs and continues instead.
    // Preserve a typed path error so each caller can retain its own containment behavior.
    pub fn is_glob_ignored(&self, relative_path: &str) -> Result<bool, GlobPathError> {
        for matcher in &self.matchers {
            if matcher.matches(relative_path)? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(text: &str) -> String {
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

    fn outcome(result: Result<bool, GlobPathError>) -> String {
        result
            .map(|value| value.to_string())
            .unwrap_or_else(|_| "path".to_owned())
    }

    #[test]
    fn dot_entries_legacy_globs_and_path_validation_keep_their_separate_contracts() {
        let cases = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/glob/ignore-rules.tsv"
        ));
        let mut count = 0;
        for line in cases.lines().filter(|line| !line.starts_with('#')) {
            let fields: Vec<_> = line.split('\t').collect();
            count += 1;
            let globs = if fields[1] == "none" {
                Vec::new()
            } else {
                fields[1].split(',').map(decode).collect()
            };
            let rules = IgnoreRules::new(globs).unwrap();
            let name = decode(fields[2]);
            let path = decode(fields[3]);
            assert_eq!(
                outcome(rules.is_ignored(&name, &path)),
                fields[4],
                "{}",
                fields[0]
            );
            assert_eq!(
                outcome(rules.is_glob_ignored(&path)),
                fields[5],
                "{}",
                fields[0]
            );
            if fields[1] == "none" {
                assert_eq!(
                    IgnoreRules::default().is_ignored(&name, &path),
                    rules.is_ignored(&name, &path)
                );
            }
        }
        assert_eq!(count, 17);
    }

    #[test]
    fn construction_compiles_every_pattern_before_any_match() {
        let cases = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/glob/oracle.tsv"
        ));
        let mut count = 0;
        for line in cases.lines().filter(|line| !line.starts_with('#')) {
            let fields: Vec<_> = line.split('\t').collect();
            count += 1;
            let pattern = decode(fields[2]);
            let first = decode("2a2a");
            let rules = IgnoreRules::new(vec![first, pattern]);
            assert_eq!(
                rules.is_err(),
                fields[1].starts_with("refused-") || fields[5].starts_with("syntax:"),
                "{}",
                fields[0]
            );
        }
        assert_eq!(count, 316);
    }
}
