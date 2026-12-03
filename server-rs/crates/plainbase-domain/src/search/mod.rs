//! The search port, its queries and hits, and the section documents it indexes.
//!
//! Private modules are re-exported flat through `crate::search`.

mod search_provider;
mod search_query;
mod section_document;

pub use search_provider::*;
pub use search_query::*;
pub use section_document::*;
