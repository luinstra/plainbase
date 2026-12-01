//! Port of `server/src/main/kotlin/com/plainbase/frameworks/config/ConfigSource.kt`.

/// Where a collapsed env-wins configuration value came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConfigSource {
    Env,
    File,
    Default,
}
