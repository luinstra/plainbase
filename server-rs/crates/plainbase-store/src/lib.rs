//! Port of `frameworks/sqldelight`, `search` and `discussion`: all SQLite code.

#![forbid(unsafe_code)]

pub mod discussion;
pub mod search;
pub mod security;
pub mod sqldelight;

#[cfg(test)]
mod test_support;
