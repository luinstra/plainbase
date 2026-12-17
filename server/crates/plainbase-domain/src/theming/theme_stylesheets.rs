//! The port that reads theme definitions and the fixed override stylesheet.

use super::{ThemeBuiltins, ThemeMode, ThemeName};
use crate::root::RootName;

/// The configured named pairs: their names in config order, and each root's assigned pair.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThemeCatalog {
    pub names: Vec<ThemeName>,
    pub roots: Vec<(RootName, ThemeName)>,
}

/// Blocking reads of complete theme definitions and the possibly empty fixed override.
pub trait ThemeStylesheets: Send + Sync {
    fn definition(&self, mode: ThemeMode) -> Vec<u8>;

    /// `override` is a reserved word in Rust, hence the raw identifier.
    fn r#override(&self) -> Vec<u8>;

    fn catalog(&self) -> ThemeCatalog {
        ThemeCatalog::default()
    }

    /// A named pair's complete definition for `mode`, or `None` when the name is not in the catalog.
    fn named(&self, _name: &ThemeName, _mode: ThemeMode) -> Option<Vec<u8>> {
        None
    }
}

/// Bundled-only, filesystem-free construction that never reads the process working directory.
#[derive(Debug)]
pub struct BundledThemeStylesheets {
    builtins: ThemeBuiltins,
}

impl BundledThemeStylesheets {
    pub fn new(builtins: ThemeBuiltins) -> Self {
        Self { builtins }
    }
}

impl ThemeStylesheets for BundledThemeStylesheets {
    fn definition(&self, mode: ThemeMode) -> Vec<u8> {
        self.builtins.definition(mode).to_vec()
    }

    fn r#override(&self) -> Vec<u8> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bundled_only_port_serves_both_complete_definitions_and_an_empty_override() {
        let adapter = BundledThemeStylesheets::new(ThemeBuiltins {
            light: b"light builtin".to_vec(),
            dark: b"dark builtin".to_vec(),
        });
        assert_eq!(adapter.definition(ThemeMode::Light), b"light builtin");
        assert_eq!(adapter.definition(ThemeMode::Dark), b"dark builtin");
        assert_eq!(adapter.r#override(), Vec::<u8>::new());
    }
}
