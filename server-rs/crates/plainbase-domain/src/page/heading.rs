//! Port of `server/src/main/kotlin/com/plainbase/domain/page/Heading.kt`.

/// A single rendered heading: its allocated anchor `id`, its `level` (h1 to h6), and the `text`
/// content the slugger consumed. Document order is the order these appear in a rendered page's
/// headings list.
///
/// This is the per-heading element of the REST `headings` payload, the `heading_not_found` recovery
/// list and the SPA's table of contents. The byte positions are internal renderer metadata and are not
/// fields of the heading DTO.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Heading {
    /// The page-unique anchor id (allocated in document order).
    pub id: String,
    /// The heading level, 1 to 6.
    pub level: i32,
    /// The text content the slugger received (markup stripped, code, alt and link text kept).
    pub text: String,
    /// The heading's absolute start byte in the original UTF-8 page, when its body is valid UTF-8.
    pub byte_start: Option<usize>,
    /// The heading's absolute exclusive end byte in the original UTF-8 page, when available.
    pub byte_end: Option<usize>,
}
