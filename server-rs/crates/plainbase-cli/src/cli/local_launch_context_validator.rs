//! Port of `server/src/main/kotlin/com/plainbase/frameworks/cli/LocalLaunchContextValidator.kt`.

use std::error::Error;
use std::fmt;
use std::path::Path;

use indexmap::IndexMap;
use plainbase_config::{
    ConfigInputCatalog, ConfigLoadError, ConfigLoader, ResolvedStatePaths, Setting,
};

use crate::cli::PathWire;

pub const UNSAFE_PATH_INPUT: &str =
    "path input cannot be represented safely; use a UTF-8 locale and valid Unicode paths";

/// Trusted original invocation inputs are mandatory; emitted fields never supply authority.
#[derive(Debug)]
pub struct LocalLaunchContextValidator;

impl LocalLaunchContextValidator {
    /// Checks only the value that selects the state directory (DATA_DIR when present, else HOME) and the
    /// invocation directory, then selects the state paths and observes legacy state.
    pub fn observe(
        env: &IndexMap<String, String>,
        invocation_cwd: &Path,
        legacy_probe_dir: &Path,
    ) -> Result<ResolvedStatePaths, LaunchContextError> {
        let contributing = ConfigInputCatalog::environment(env, Setting::DataDir)
            .or_else(|| ConfigInputCatalog::environment(env, Setting::Home));
        // Captured environment bytes that are not UTF-8 arrive as U+FFFD, and a directory that is not UTF-8
        // has no text form at all; both are refused before any filesystem observation.
        let cwd_safe = invocation_cwd
            .to_str()
            .is_some_and(PathWire::safe_path_text);
        if !contributing.is_none_or(PathWire::safe_path_text) || !cwd_safe {
            return Err(LaunchContextError::UnsafePathInput);
        }
        Ok(ConfigLoader::observe_state_paths(
            env,
            invocation_cwd,
            legacy_probe_dir,
        )?)
    }
}

/// Why the launch context could not be observed.
#[derive(Debug)]
pub enum LaunchContextError {
    /// The contributing value or the invocation directory cannot be represented as valid Unicode text.
    UnsafePathInput,
    /// State path selection or legacy observation refused.
    Load(ConfigLoadError),
}

impl fmt::Display for LaunchContextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsafePathInput => f.write_str(UNSAFE_PATH_INPUT),
            Self::Load(error) => error.fmt(f),
        }
    }
}

impl Error for LaunchContextError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::UnsafePathInput => None,
            Self::Load(error) => error.source(),
        }
    }
}

impl From<ConfigLoadError> for LaunchContextError {
    fn from(error: ConfigLoadError) -> Self {
        Self::Load(error)
    }
}
