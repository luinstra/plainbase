//! Markdown rendering and heading-id slugs.
//!
//! Private modules are re-exported flat through `crate::render`.

mod heading_slugger;
mod markdown_renderer;

pub use heading_slugger::*;
pub use markdown_renderer::*;
