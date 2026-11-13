//! Kotlin package `com.plainbase.domain.page`.
//!
//! Private modules are re-exported through `crate::page`.
#![allow(unused_imports, clippy::module_inception)]

mod citation;
mod frontmatter;
mod frontmatter_block;
mod frontmatter_parser;
mod heading;
mod page_id;
mod page_index;
mod page_index_view;
mod proposal_id;

pub use citation::*;
pub use frontmatter::*;
pub use frontmatter_block::*;
pub use frontmatter_parser::*;
pub use heading::*;
pub use page_id::*;
pub use page_index::*;
pub use page_index_view::*;
pub use proposal_id::*;
