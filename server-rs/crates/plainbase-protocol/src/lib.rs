//! REST and MCP wire shapes, validation, and encoding.
#![forbid(unsafe_code)]

pub mod rest;

mod canonical_ids;
mod discussion_dtos;
mod discussion_request_parser;
mod discussion_transport_facade;
mod error_dtos;
mod json_tree;
mod proposal_dtos;
mod propose_command_parse;
mod propose_command_parser;
mod read_dtos;
mod rest_dtos;
mod rest_json;
mod search_dtos;
mod wire_text;
mod write_conflict_reason;

pub use canonical_ids::*;
pub use discussion_dtos::*;
pub use discussion_request_parser::*;
pub use discussion_transport_facade::*;
pub use error_dtos::*;
pub use json_tree::*;
pub use proposal_dtos::*;
pub use propose_command_parse::*;
pub use propose_command_parser::*;
pub use read_dtos::*;
pub use rest_dtos::*;
pub use rest_json::*;
pub use search_dtos::*;
pub use wire_text::*;
pub use write_conflict_reason::*;
