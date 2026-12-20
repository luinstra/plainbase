//! Shared fixtures for Plainbase integration tests.

#![forbid(unsafe_code)]

mod absence;
mod discussion;
mod index;
mod object_world;
mod watch;

pub use absence::*;
pub use discussion::*;
pub use index::*;
pub use object_world::*;
pub use watch::*;

#[cfg(test)]
mod tests {
    #[test]
    fn frontend_fixture_has_distinct_nonempty_files() {
        macro_rules! fixture_files {
            ($($path:literal),+ $(,)?) => {
                [$(($path, include_bytes!(concat!("../fixtures/frontend/", $path)).as_slice())),+]
            };
        }

        let files = fixture_files![
            "index.html",
            "assets/index-fixture.js",
            "assets/index-fixture.css",
            "_plainbase/plainbase-theme-light.css",
            "_plainbase/plainbase-theme-dark.css",
            "favicon.svg",
            "apple-touch-icon.png",
            "plainbase-logo.svg",
            "plainbase-logo-dark.svg",
            "plainbase-theme-generic.css",
            "fonts/ibm-plex-sans-400.woff2",
        ];
        assert_eq!(files.len(), 11);
        for (index, (path, bytes)) in files.iter().enumerate() {
            assert!(!bytes.is_empty(), "{path} is empty");
            for (previous_path, previous_bytes) in &files[..index] {
                assert!(
                    bytes != previous_bytes,
                    "{path} and {previous_path} have identical bytes"
                );
            }
        }
    }
}
