//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/dto/PreviewDtos.kt`.

use serde::Serialize;

use crate::HeadingDto;

// Preview markup evolves with the renderer; only its wire keys are stable by convention.
// Asset upload is also a convenience surface rather than a frozen response contract.
/// Sanitized, link-rewritten body HTML and headings in document order for the editor TOC.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct PreviewResponse {
    pub html: String,
    pub headings: Vec<HeadingDto>,
}

/// The served asset URL from the post-write snapshot, content-relative path and content hash.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct AssetUploadResponse {
    pub url: String,
    pub path: String,
    pub content_hash: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rest_json::tests::{encoded_tree, wire_golden};

    #[test]
    fn preview_response_matches_the_shared_wire_golden() {
        let response = PreviewResponse {
            html: "<h1 id=\"deploy-guide\" data-pb-src=\"0-14\">Deploy Guide</h1>".to_owned(),
            headings: vec![HeadingDto {
                id: "deploy-guide".to_owned(),
                level: 1,
                text: "Deploy Guide".to_owned(),
            }],
        };
        assert_eq!(encoded_tree(&response), wire_golden("previewResponse"));
    }
}
