//! All SQLite code: the app database, the search and discussion databases, and the server key store.

#![forbid(unsafe_code)]

pub mod app_db;
pub mod discussion;
pub mod search;
pub mod security;

#[cfg(test)]
mod test_support;
