//! Port of `frameworks/protocol` and `frameworks/ktor/dto`: REST and MCP wire shapes.
#![forbid(unsafe_code)]

pub mod rest;

mod canonical_ids;
mod discussion_dtos;
mod discussion_request_parser;
mod discussion_transport_facade;
mod error_dtos;
mod json_tree;
mod kotlin_text;
mod proposal_dtos;
mod propose_command_parse;
mod propose_command_parser;
mod read_dtos;
mod rest_dtos;
mod rest_json;
mod search_dtos;
mod write_conflict_reason;

#[allow(unused_imports)]
pub use canonical_ids::*;
#[allow(unused_imports)]
pub use discussion_dtos::*;
#[allow(unused_imports)]
pub use discussion_request_parser::*;
#[allow(unused_imports)]
pub use discussion_transport_facade::*;
#[allow(unused_imports)]
pub use error_dtos::*;
#[allow(unused_imports)]
pub use json_tree::*;
#[allow(unused_imports)]
pub use kotlin_text::*;
#[allow(unused_imports)]
pub use proposal_dtos::*;
#[allow(unused_imports)]
pub use propose_command_parse::*;
#[allow(unused_imports)]
pub use propose_command_parser::*;
#[allow(unused_imports)]
pub use read_dtos::*;
#[allow(unused_imports)]
pub use rest_dtos::*;
#[allow(unused_imports)]
pub use rest_json::*;
#[allow(unused_imports)]
pub use search_dtos::*;
#[allow(unused_imports)]
pub use write_conflict_reason::*;
