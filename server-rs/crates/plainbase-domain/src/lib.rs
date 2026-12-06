//! The domain model, rules and services. No tokio, filesystem, network or database crates.

// A local `#[allow]` cannot reopen unsafe code here, so no code in this crate can forge a capability token whose
// fields are private.
#![forbid(unsafe_code)]

pub mod compat;
pub mod content;
pub mod discussion;
pub mod history;
#[cfg(test)]
#[path = "../../plainbase-testkit/tests/support/log_capture.rs"]
mod log_capture;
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
