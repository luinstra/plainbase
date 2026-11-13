//! Port of `frameworks/git`.

#![forbid(unsafe_code)]

mod git_bundle_dr;
mod git_cli_history_provider;
mod git_executor;
mod git_plumbing;
mod git_repo_locks;
mod native_root_guard;
mod no_op_history_provider;

#[allow(unused_imports)]
pub use git_bundle_dr::*;
#[allow(unused_imports)]
pub use git_cli_history_provider::*;
#[allow(unused_imports)]
pub use git_executor::*;
#[allow(unused_imports)]
pub use git_plumbing::*;
#[allow(unused_imports)]
pub use git_repo_locks::*;
#[allow(unused_imports)]
pub use native_root_guard::*;
#[allow(unused_imports)]
pub use no_op_history_provider::*;
