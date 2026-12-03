//! Persistence ports for app-database state; the SQLite adapters live in `plainbase-store`'s `app_db` module.
//!
//! Private modules are re-exported flat through `crate::repository`.

mod api_token_repository;
mod audit_repository;
mod dirty_page_repository;
mod id_map_repository;
mod page_checkpoint_repository;
mod proposal_repository;
mod retirement_repository;
mod role_repository;
mod root_topology_repository;
mod session_repository;
mod setup_token_repository;
mod transaction_runner;
mod url_alias_repository;
mod user_repository;

pub use api_token_repository::*;
pub use audit_repository::*;
pub use dirty_page_repository::*;
pub use id_map_repository::*;
pub use page_checkpoint_repository::*;
pub use proposal_repository::*;
pub use retirement_repository::*;
pub use role_repository::*;
pub use root_topology_repository::*;
pub use session_repository::*;
pub use setup_token_repository::*;
pub use transaction_runner::*;
pub use url_alias_repository::*;
pub use user_repository::*;
