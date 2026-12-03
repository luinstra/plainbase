//! Port of `frameworks/sqldelight`, `search` and `discussion`: all SQLite code.

#![forbid(unsafe_code)]

pub mod app_db;
pub mod discussion;
pub mod search;
pub mod security;

#[cfg(test)]
mod test_support;
