//! Port of `com.plainbase.domain`. No tokio, filesystem, network or database crates.

// D10: a local `#[allow]` cannot reopen unsafe code here, so no code in this crate can forge a capability token whose
// fields are private.
#![forbid(unsafe_code)]

pub mod content;
pub mod discussion;
pub mod history;
pub mod kt;
pub mod model;
pub mod page;
pub mod principal;
#[cfg(test)]
mod regex_oracle;
pub mod render;
pub mod repository;
pub mod root;
pub mod search;
pub mod service;
pub mod theming;
mod uuid_id;
