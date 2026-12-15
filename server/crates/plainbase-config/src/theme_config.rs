//! The selected themes and the theme keys rejected while decoding.

use plainbase_domain::root::RootName;
use plainbase_domain::theming::{ThemeName, ThemeSelection};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThemeConfig {
    pub selection: ThemeSelection,
    /// Named pairs in config order.
    pub named: Vec<(ThemeName, ThemeSelection)>,
    /// Each root's named pair, in config order.
    pub roots: Vec<(RootName, ThemeName)>,
    pub rejections: Vec<ThemeKeyRejection>,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            selection: ThemeSelection::BUNDLED,
            named: Vec::new(),
            roots: Vec::new(),
            rejections: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThemeKeyRejection {
    pub key: String,
    pub reason: ThemeRejectionReason,
    pub value_type: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThemeRejectionReason {
    NotABlock,
    Null,
    NotAString,
    Blank,
    NotALeaf,
    OverrideName,
    NotAName,
    UnknownTheme,
    UnknownRoot,
}
