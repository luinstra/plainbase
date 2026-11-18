//! Port of `frameworks/markdown`.

#![forbid(unsafe_code)]

mod autolink;
mod frontmatter_reader;
mod pulldown_renderer;

pub use frontmatter_reader::FrontmatterReader;
pub use pulldown_renderer::{PAGE_OPTIONS, PulldownRenderer};

#[cfg(test)]
mod renderer_tests;
