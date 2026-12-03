//! The server-owned top-level URL segments.

/// The server-owned URL segments shared by domain URL emission and framework route registration.
/// Framework registrations import these values directly, so registrations and emitted links have one source.
#[derive(Debug)]
pub struct ServerTopLevel;

impl ServerTopLevel {
    pub const API: &str = "api";
    pub const ASSETS: &str = "assets";
    pub const BROWSE: &str = "browse";
    pub const HEALTHZ: &str = "healthz";
    pub const PERMALINK: &str = "p";
    pub const PLAINBASE: &str = "_plainbase";

    /// In declaration order.
    pub const SEGMENTS: &[&str] = &[
        Self::API,
        Self::ASSETS,
        Self::BROWSE,
        Self::HEALTHZ,
        Self::PERMALINK,
        Self::PLAINBASE,
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_keep_their_declaration_order() {
        assert_eq!(
            ServerTopLevel::SEGMENTS,
            ["api", "assets", "browse", "healthz", "p", "_plainbase"]
        );
    }
}
