//! Safe wrapper over macOS FSEvents streams for the content watcher; every `unsafe` block in the server lives here.

#[cfg(target_os = "macos")]
mod stream;

#[cfg(target_os = "macos")]
#[allow(unused_imports)]
pub use stream::*;
