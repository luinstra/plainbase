//! Lexical resolution of DATA_DIR and invocation-relative paths.

use std::path::{Component, Path, PathBuf};

use indexmap::IndexMap;
use plainbase_domain::compat;

use crate::{ConfigInputCatalog, Setting};

pub const INVALID_INVOCATION_CWD: &str = "invocation CWD must be an absolute path";
pub const BLANK_DATA_DIR: &str = "DATA_DIR must be nonblank; set an explicit absolute DATA_DIR";
pub const INVALID_HOME: &str = "HOME must be a nonblank valid absolute path when DATA_DIR is absent; set an explicit absolute DATA_DIR";

/// Lexical selection only; ConfigLoader owns observation of the legacy directory.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ResolvedStatePaths {
    pub data_dir: PathBuf,
    pub invocation_cwd: PathBuf,
    pub source: StatePathSource,
}

impl ResolvedStatePaths {
    pub fn path_mode(&self) -> &'static str {
        self.source.path_mode()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StatePathSource {
    DataDirEnv,
    HomeEnv,
}

impl StatePathSource {
    pub const fn wire_name(self) -> &'static str {
        match self {
            Self::DataDirEnv => "data_dir_env",
            Self::HomeEnv => "home_env",
        }
    }

    pub const fn path_mode(self) -> &'static str {
        match self {
            Self::DataDirEnv => "explicit",
            Self::HomeEnv => "implicit_home",
        }
    }
}

/// Shared lexical resolution; filesystem observation and HOCON resolution have separate owners.
pub fn invocation_path(path: &Path, cwd: &Path) -> PathBuf {
    normalize_path(&cwd.join(path))
}

// Lexical normalization: missing paths and symlinks are not observed.
fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(
                    normalized.components().next_back(),
                    Some(Component::Normal(_))
                ) {
                    normalized.pop();
                } else if !normalized.has_root() {
                    normalized.push("..");
                }
            }
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

// InvalidPath stays distinct for DATA_DIR because the paths command gives it a dedicated diagnostic,
// while an invalid HOME path becomes INVALID_HOME.
pub fn resolve_state_paths(
    env: &IndexMap<String, String>,
    invocation_cwd: &Path,
) -> Result<ResolvedStatePaths, StatePathsError> {
    if !invocation_cwd.is_absolute() {
        return Err(StatePathsError::InvalidInvocationCwd);
    }
    let cwd = normalize_path(invocation_cwd);
    if let Some(explicit) = ConfigInputCatalog::environment(env, Setting::DataDir) {
        // Refuse whitespace-only DATA_DIR (U+001C to U+001F count, U+0085 does not), without trimming paths.
        if compat::is_blank(explicit) {
            return Err(StatePathsError::BlankDataDir);
        }
        // A Unix path cannot hold NUL, but Rust paths accept it until filesystem access, so refuse it here.
        if explicit.contains('\0') {
            return Err(StatePathsError::InvalidPath {
                input: explicit.to_owned(),
            });
        }
        return Ok(ResolvedStatePaths {
            data_dir: invocation_path(Path::new(explicit), &cwd),
            invocation_cwd: cwd,
            source: StatePathSource::DataDirEnv,
        });
    }
    let home = ConfigInputCatalog::environment(env, Setting::Home)
        .filter(|home| !compat::is_blank(home) && !home.contains('\0'))
        .ok_or(StatePathsError::InvalidHome)?;
    let path = Path::new(home);
    if !path.is_absolute() {
        return Err(StatePathsError::InvalidHome);
    }
    Ok(ResolvedStatePaths {
        data_dir: normalize_path(&path.join(".plainbase")),
        invocation_cwd: cwd,
        source: StatePathSource::HomeEnv,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StatePathsError {
    #[error("{INVALID_INVOCATION_CWD}")]
    InvalidInvocationCwd,
    #[error("{BLANK_DATA_DIR}")]
    BlankDataDir,
    #[error("{INVALID_HOME}")]
    InvalidHome,
    #[error("path contains a NUL character: {input}")]
    InvalidPath { input: String },
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::config_input_catalog::oracle;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../target")
                .join(format!(
                    "pb-state-selection-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
            // The target dir is absent in a fresh checkout whose CARGO_TARGET_DIR points elsewhere.
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::create_dir(&path).unwrap();
            Self(normalize_path(&path))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    fn env(key: &str, value: &str) -> IndexMap<String, String> {
        IndexMap::from([(key.to_owned(), value.to_owned())])
    }

    #[test]
    fn typed_selection_preserves_explicit_origin_even_when_identical_to_default() {
        let fixture = Fixture::new();
        let base = &fixture.0;
        let home = base.join("home ü ");
        let cwd = base.join("launch/../cwd");
        let implicit = resolve_state_paths(&env("HOME", home.to_str().unwrap()), &cwd).unwrap();
        assert_eq!(implicit.data_dir, home.join(".plainbase"));
        assert_eq!(implicit.invocation_cwd, base.join("cwd"));
        assert_eq!(implicit.source, StatePathSource::HomeEnv);
        assert_eq!(implicit.path_mode(), "implicit_home");
        let explicit =
            resolve_state_paths(&env("DATA_DIR", implicit.data_dir.to_str().unwrap()), &cwd)
                .unwrap();
        assert_eq!(explicit.data_dir, implicit.data_dir);
        assert_eq!(explicit.source, StatePathSource::DataDirEnv);
        assert_eq!(explicit.path_mode(), "explicit");
        for path in ["state ü /../final ü ", "~/literal"] {
            assert_eq!(
                resolve_state_paths(&env("DATA_DIR", path), &cwd)
                    .unwrap()
                    .data_dir,
                normalize_path(&base.join("cwd").join(path))
            );
        }
        assert!(!home.exists());
        assert_eq!(std::fs::read_dir(base).unwrap().count(), 0);
    }

    #[test]
    fn selection_keeps_released_error_categories_and_refuses_relative_injected_cwd() {
        let fixture = Fixture::new();
        let base = &fixture.0;
        assert!(matches!(
            resolve_state_paths(&env("DATA_DIR", "bad\0data"), base),
            Err(StatePathsError::InvalidPath { .. })
        ));
        for home in [
            None,
            Some(""),
            Some(" "),
            Some("relative"),
            Some("bad\0home"),
        ] {
            let mut values = home.map(|home| env("HOME", home)).unwrap_or_default();
            assert_eq!(
                resolve_state_paths(&values, base),
                Err(StatePathsError::InvalidHome)
            );
            values.insert("DATA_DIR".to_owned(), "explicit".to_owned());
            assert_eq!(
                resolve_state_paths(&values, base).unwrap().data_dir,
                base.join("explicit")
            );
        }
        for blank in ["", " \t "] {
            let mut values = env("DATA_DIR", blank);
            values.insert("HOME".to_owned(), base.to_str().unwrap().to_owned());
            assert_eq!(
                resolve_state_paths(&values, base),
                Err(StatePathsError::BlankDataDir)
            );
        }
        assert_eq!(
            resolve_state_paths(&env("DATA_DIR", "/state"), Path::new("relative"))
                .unwrap_err()
                .to_string(),
            "invocation CWD must be an absolute path"
        );
    }

    #[test]
    fn lexical_paths_and_refusal_messages_match_the_oracle_dump() {
        let mut mapped = 0;
        for (label, expected) in oracle::rows("state") {
            let label = label.unwrap();
            // The recording words a NUL path in JVM text; Plainbase uses its own words around the same input.
            let expected = match expected.strip_prefix("InvalidPathException:") {
                Some(recorded) => {
                    mapped += 1;
                    let (_, input) = recorded.split_once(": ").unwrap();
                    format!("InvalidPathException:path contains a NUL character: {input}")
                }
                None => expected,
            };
            let (key, value) = label.split_once(':').unwrap();
            let actual = match resolve_state_paths(&env(key, value), Path::new("/launch/../cwd")) {
                Ok(paths) => format!(
                    "OK:{}:{}:{}:{}",
                    paths.data_dir.display(),
                    paths.invocation_cwd.display(),
                    paths.source.wire_name(),
                    paths.path_mode()
                ),
                Err(error) => format!(
                    "{}:{error}",
                    if matches!(error, StatePathsError::InvalidPath { .. }) {
                        "InvalidPathException"
                    } else {
                        "IllegalArgumentException"
                    }
                ),
            };
            assert_eq!(actual, expected, "{label:?}");
        }
        assert_eq!(mapped, 1);
    }

    #[test]
    fn invocation_path_normalizes_lexically_and_an_absolute_path_replaces_cwd() {
        for (path, cwd, expected) in [
            ("/state/../../final", "/cwd", "/final"),
            ("", "/cwd", "/cwd"),
            ("a//./b/../c/", "/cwd", "/cwd/a/c"),
            ("../x", "../cwd", "../x"),
            ("..", "/", "/"),
        ] {
            assert_eq!(
                invocation_path(Path::new(path), Path::new(cwd)).as_os_str(),
                Path::new(expected).as_os_str()
            );
        }
    }
}
