//! Port of `frameworks/markdown`.

#![forbid(unsafe_code)]

mod callout_adapter;
mod flexmark_renderer;
mod frontmatter_reader;

#[allow(unused_imports)]
pub use callout_adapter::*;
#[allow(unused_imports)]
pub use flexmark_renderer::*;
#[allow(unused_imports)]
pub use frontmatter_reader::*;
