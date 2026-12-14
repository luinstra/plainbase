//! Where a configuration value came from.

/// Where a collapsed env-wins configuration value came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConfigSource {
    Env,
    File,
    Default,
}
