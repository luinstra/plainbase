//! Include as `pub mod support;` so helpers unused by a target do not trigger dead-code warnings.
pub mod ambiguous_id_map;
pub mod child;
pub mod command;
pub mod db;
pub mod discussion_seed;
pub mod fake_watch;
pub mod golden;
mod grants;
pub mod hook_child;
pub mod ids;
pub mod liveness;
mod log_capture;
pub mod mcp;
pub mod mcp_result;
pub mod okf_oracle;
pub mod raw_http;
pub mod rest;
pub mod rest_auth;
pub mod rest_module;
pub mod rest_multiroot;
pub mod rest_watching;
pub mod rest_write;
pub mod selected_suite;

#[allow(unused_imports)]
pub use grants::*;
#[allow(unused_imports)]
pub use log_capture::*;
