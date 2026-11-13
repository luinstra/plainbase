//! Kotlin package `com.plainbase.domain.model`.
//!
//! Private modules are re-exported through `crate::model`.
#![allow(unused_imports, clippy::module_inception)]

mod identity_issue;
mod link_outcome;
mod page_link;
mod write_outcome;

pub use identity_issue::*;
pub use link_outcome::*;
pub use page_link::*;
pub use write_outcome::*;
