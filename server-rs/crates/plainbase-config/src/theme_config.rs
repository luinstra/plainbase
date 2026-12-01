//! Port of `server/src/main/kotlin/com/plainbase/frameworks/config/ThemeConfig.kt`.

use plainbase_domain::theming::ThemeSelection;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThemeConfig {
    pub selection: ThemeSelection,
    pub rejections: Vec<ThemeKeyRejection>,
}

impl Default for ThemeConfig {
    fn default() -> Self {
        Self {
            selection: ThemeSelection::BUNDLED,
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
}
