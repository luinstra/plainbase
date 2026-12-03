//! The environment and directories a command captures before loading configuration.

use std::env;
use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use indexmap::IndexMap;
use plainbase_domain::compat;

use crate::{
    ConfigLoadError, ConfigLoader, DecodedConfiguration, PlainbaseConfig, StatePathsError,
    invocation_path,
};

/// Inputs captured at the command boundary. Only selected nonsecret path context may be recorded.
pub struct InvocationInputs {
    environment: IndexMap<String, String>,
    cwd: PathBuf,
    legacy_probe_dir: PathBuf,
}

impl InvocationInputs {
    /// Takes an owned environment snapshot and two absolute directories.
    pub fn new(
        environment: IndexMap<String, String>,
        cwd: PathBuf,
        legacy_probe_dir: PathBuf,
    ) -> Result<Self, StatePathsError> {
        if !cwd.is_absolute() || !legacy_probe_dir.is_absolute() {
            return Err(StatePathsError::InvalidInvocationCwd);
        }
        Ok(Self {
            environment,
            cwd,
            legacy_probe_dir,
        })
    }

    /// Raw environment inputs for configuration loading. Values may contain secrets.
    pub fn environment(&self) -> &IndexMap<String, String> {
        &self.environment
    }

    pub fn cwd(&self) -> &Path {
        &self.cwd
    }

    pub fn legacy_probe_dir(&self) -> &Path {
        &self.legacy_probe_dir
    }

    /// Loads from the captured inputs with provenance.
    pub fn observe(&self) -> Result<DecodedConfiguration, ConfigLoadError> {
        ConfigLoader::observe_from_env_and_file(
            &self.environment,
            &self.legacy_probe_dir,
            &self.cwd,
        )
    }

    /// Loads from the captured inputs and returns only the resolved configuration.
    pub fn load(&self) -> Result<PlainbaseConfig, ConfigLoadError> {
        Ok(self.observe()?.config)
    }

    /// Captures the current directory while using the supplied environment snapshot.
    pub fn capture_for(environment: IndexMap<String, String>) -> io::Result<Self> {
        let cwd = invocation_path(Path::new(""), &env::current_dir()?);
        Ok(Self {
            environment,
            legacy_probe_dir: cwd.clone(),
            cwd,
        })
    }

    /// Captures the process environment and current directory for a command.
    pub fn capture() -> io::Result<Self> {
        Self::capture_for(
            env::vars_os()
                .map(|(name, value)| (environment_text(name), environment_text(value)))
                .collect(),
        )
    }
}

fn environment_text(value: OsString) -> String {
    // Environment bytes are read as text, replacing malformed UTF-8 rather than refusing it.
    value
        .into_string()
        .unwrap_or_else(|value| compat::decode_to_string(value.as_encoded_bytes()))
}

impl fmt::Debug for InvocationInputs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InvocationInputs").finish_non_exhaustive()
    }
}

impl fmt::Display for InvocationInputs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("InvocationInputs")
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn invocation_snapshots_are_redacted_and_keep_a_separate_legacy_probe() {
        let temp = tempfile::tempdir().unwrap();
        let cwd = temp.path().join("launch");
        let probe = temp.path().join("probe");
        let home = temp.path().join("home");
        let data = home.join(".plainbase");
        fs::create_dir_all(&data).unwrap();
        fs::create_dir(&cwd).unwrap();
        fs::create_dir(&probe).unwrap();
        fs::write(
            data.join("plainbase.toml"),
            "contentDir = \"relative-file-content\"",
        )
        .unwrap();
        let env = IndexMap::from([
            ("HOME".to_owned(), home.to_str().unwrap().to_owned()),
            ("CONTENT_DIR".to_owned(), "relative-env-content".to_owned()),
            (
                "UNRELATED".to_owned(),
                "sensitive-environment-value".to_owned(),
            ),
        ]);
        let inputs = InvocationInputs::new(env.clone(), cwd.clone(), probe.clone()).unwrap();
        assert_eq!(inputs.environment(), &env);
        assert_eq!(inputs.cwd(), &cwd);
        assert_eq!(inputs.legacy_probe_dir(), &probe);
        assert_eq!(inputs.to_string(), "InvocationInputs");
        assert_eq!(format!("{inputs:?}"), "InvocationInputs { .. }");
        assert_eq!(
            inputs.load().unwrap().content_dir,
            cwd.join("relative-env-content")
        );

        let legacy = probe.join("data");
        fs::create_dir(&legacy).unwrap();
        fs::write(legacy.join("plainbase.db"), "legacy").unwrap();
        assert!(matches!(
            inputs.load(),
            Err(ConfigLoadError::LegacyState(_))
        ));
        for (cwd, probe) in [
            (PathBuf::from("relative"), probe),
            (cwd, PathBuf::from("relative")),
        ] {
            assert!(matches!(
                InvocationInputs::new(env.clone(), cwd, probe),
                Err(StatePathsError::InvalidInvocationCwd)
            ));
        }
    }

    #[test]
    fn capture_uses_the_process_directory_and_the_requested_environment() {
        let cwd = invocation_path(Path::new(""), &env::current_dir().unwrap());
        let env = IndexMap::from([("DATA_DIR".to_owned(), "relative-state".to_owned())]);
        let inputs = InvocationInputs::capture_for(env.clone()).unwrap();
        assert_eq!(inputs.environment(), &env);
        assert_eq!(inputs.cwd(), cwd);
        assert_eq!(inputs.legacy_probe_dir(), cwd);
        assert_eq!(inputs.load().unwrap().data_dir, cwd.join("relative-state"));
        let process = InvocationInputs::capture().unwrap();
        assert_eq!(process.cwd(), cwd);
        assert_eq!(process.legacy_probe_dir(), cwd);
        assert_eq!(
            process.environment().get("HOME").cloned(),
            env::var_os("HOME").map(environment_text)
        );
    }
}
