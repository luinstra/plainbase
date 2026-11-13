//! Port of `server/src/main/kotlin/com/plainbase/frameworks/mcp/McpAmbiguousDtos.kt`.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpAmbiguousCandidate {
    pub root: String,
    pub id: String,
}

/// Flat response: each root/id pair is a retry pin for an ambiguous page or discussion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpAmbiguousResponse {
    pub code: String,
    pub id: String,
    pub candidates: Vec<McpAmbiguousCandidate>,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ambiguity response preserves its flat root/id retry candidates on the wire.
    #[test]
    fn ambiguity_response_preserves_its_literal_wire_bytes_and_round_trips() {
        let golden = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/mcp/ambiguity.json"
        ));
        assert_eq!(golden.lines().count(), 1);
        let input = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/mcp/ambiguity-input.tsv"
        ));
        assert_eq!(input.lines().count(), 3);
        let mut rows = input.lines();
        let mut fields = rows.next().unwrap().split('\t');
        let value = McpAmbiguousResponse {
            code: fields.next().unwrap().into(),
            id: fields.next().unwrap().into(),
            candidates: rows
                .map(|row| {
                    let (root, id) = row.split_once('\t').unwrap();
                    McpAmbiguousCandidate {
                        root: root.into(),
                        id: id.into(),
                    }
                })
                .collect(),
            message: fields.next().unwrap().into(),
        };
        let encoded = serde_json::to_string(&value).unwrap();
        assert_eq!(encoded, golden.strip_suffix('\n').unwrap());
        assert_eq!(
            value,
            serde_json::from_str::<McpAmbiguousResponse>(&encoded).unwrap()
        );
    }
}
