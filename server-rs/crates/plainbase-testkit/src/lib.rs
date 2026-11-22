//! Shared fixtures for Plainbase integration tests.

#![forbid(unsafe_code)]

mod absence;
mod discussion;
mod index;
mod object_world;

#[allow(unused_imports)]
pub use absence::*;
#[allow(unused_imports)]
pub use discussion::*;
#[allow(unused_imports)]
pub use index::*;
#[allow(unused_imports)]
pub use object_world::*;
