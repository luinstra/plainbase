//! Kotlin package `com.plainbase.frameworks.ktor.dto`.
//!
//! One private module per Kotlin file, re-exported flat so `crate::rest::Name` mirrors the Kotlin package.

mod auth_dtos;
mod history_dtos;
mod preview_dtos;
mod proposal_dtos;
mod rest_dtos;
mod write_dtos;

#[allow(unused_imports)]
pub use auth_dtos::*;
#[allow(unused_imports)]
pub use history_dtos::*;
#[allow(unused_imports)]
pub use preview_dtos::*;
#[allow(unused_imports)]
pub use proposal_dtos::*;
#[allow(unused_imports)]
pub use rest_dtos::*;
#[allow(unused_imports)]
pub use write_dtos::*;

#[cfg(test)]
pub(crate) mod shared_fixture {
    include!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/rest-dtos/shared.rs"
    ));
}
