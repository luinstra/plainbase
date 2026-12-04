//! Shared outcome and link types: identity issues, link outcomes, page links and write outcomes.
//!
//! Private modules are re-exported through `crate::model`.

mod identity_issue;
mod link_outcome;
mod page_link;
mod write_outcome;

pub use identity_issue::*;
pub use link_outcome::*;
pub use page_link::*;
pub use write_outcome::*;
