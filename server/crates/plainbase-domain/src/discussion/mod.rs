//! Page discussions: anchored comment threads stored as marker and comment files, and the rows derived from them.
//!
//! Private modules are re-exported through `crate::discussion`.

mod anchor;
mod discussion_assembly;
mod discussion_codec;
mod discussion_ids;
mod discussion_index;
mod discussion_layout;
mod discussion_model;
mod discussion_page_source;
mod discussion_persistence_failure;
mod discussion_records;
mod discussion_rows;
mod discussion_store;
mod discussion_watch_sink;
mod heading_path;
mod identity_digest;
mod kmp_matcher;
mod page_attachment;
mod page_bytes;
mod placement;
mod reanchor;
mod row_derivation;
mod selection_resolver;

pub use anchor::*;
pub use discussion_assembly::*;
pub use discussion_codec::*;
pub use discussion_ids::*;
pub use discussion_index::*;
pub use discussion_layout::*;
pub use discussion_model::*;
pub use discussion_page_source::*;
pub use discussion_persistence_failure::*;
pub use discussion_records::*;
pub use discussion_rows::*;
pub use discussion_store::*;
pub use discussion_watch_sink::*;
pub use heading_path::*;
pub use identity_digest::*;
pub use kmp_matcher::*;
pub use page_attachment::*;
pub use page_bytes::*;
pub use placement::*;
pub use reanchor::*;
pub use row_derivation::*;
pub use selection_resolver::*;
