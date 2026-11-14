//! Port of `server/src/main/kotlin/com/plainbase/frameworks/protocol/SearchDtos.kt`.

use plainbase_domain::search::Highlight;
use plainbase_domain::service::{SearchHitPayload, SearchPayload};
use serde::Serialize;

use crate::{CitationDto, serialize_kotlin_double};

/// The frozen `GET /api/v1/search` wire shape.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SearchResponse {
    pub query: String,
    pub engine: String,
    pub limit: i32,
    pub offset: i32,
    pub total: i64,
    pub hits: Vec<SearchHitDto>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SearchHitDto {
    pub page_id: String,
    /// The hit's root-name slug, an additive amendment for multi-root.
    pub root: String,
    pub path: String,
    pub url: Option<String>,
    pub title: String,
    pub heading_id: Option<String>,
    pub heading_text: Option<String>,
    pub heading_path: Vec<String>,
    pub snippet: String,
    pub highlights: Vec<HighlightDto>,
    // JDK double formatting is part of the wire contract; serde's formatter changes the bytes.
    #[serde(serialize_with = "serialize_kotlin_double")]
    pub score: f64,
    pub citation: CitationDto,
}

/// Half-open `[start, end)` offsets into `snippet`, in UTF-16 code units rather than UTF-8 bytes.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct HighlightDto {
    pub start: i32,
    pub end: i32,
}

impl From<&SearchPayload> for SearchResponse {
    fn from(payload: &SearchPayload) -> Self {
        Self {
            query: payload.query.clone(),
            engine: payload.engine.clone(),
            limit: payload.limit,
            offset: payload.offset,
            total: payload.total,
            hits: payload.hits.iter().map(SearchHitDto::from).collect(),
        }
    }
}

impl From<&SearchHitPayload> for SearchHitDto {
    fn from(hit: &SearchHitPayload) -> Self {
        Self {
            page_id: hit.page_id.value(),
            root: hit.root.value().to_owned(),
            path: hit.path.value(),
            url: hit.url.clone(),
            title: hit.title.clone(),
            heading_id: hit.heading_id.clone(),
            heading_text: hit.heading_text.clone(),
            heading_path: hit.heading_path.clone(),
            snippet: hit.snippet.clone(),
            highlights: hit.highlights.iter().map(HighlightDto::from).collect(),
            score: hit.score,
            citation: CitationDto::from(&hit.citation),
        }
    }
}

impl From<&Highlight> for HighlightDto {
    fn from(highlight: &Highlight) -> Self {
        Self {
            start: highlight.start,
            end: highlight.end,
        }
    }
}

#[cfg(test)]
mod tests {
    use plainbase_domain::content::TreePath;
    use plainbase_domain::page::{Citation, PageId};
    use plainbase_domain::root::RootName;
    use serde_json::Value;

    use super::*;
    use crate::rest_json::tests::wire_golden;

    fn cases() -> Vec<Value> {
        serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/search-dtos/cases.json"
        )))
        .unwrap()
    }

    fn text(value: &Value, key: &str) -> String {
        value[key].as_str().unwrap().to_owned()
    }

    fn optional(value: &Value, key: &str) -> Option<String> {
        value[key].as_str().map(str::to_owned)
    }

    fn integer(value: &Value, key: &str) -> i32 {
        value[key].as_i64().unwrap().try_into().unwrap()
    }

    fn payload(value: &Value) -> SearchPayload {
        SearchPayload {
            query: text(value, "query"),
            engine: text(value, "engine"),
            limit: integer(value, "limit"),
            offset: integer(value, "offset"),
            total: value["total"].as_i64().unwrap(),
            hits: value["hits"]
                .as_array()
                .unwrap()
                .iter()
                .map(|hit| {
                    let citation = &hit["citation"];
                    SearchHitPayload {
                        page_id: PageId::require(&text(hit, "page_id")).unwrap(),
                        root: RootName::require(&text(hit, "root")).unwrap(),
                        path: TreePath::require(&text(hit, "path")).unwrap(),
                        url: optional(hit, "url"),
                        title: text(hit, "title"),
                        heading_id: optional(hit, "heading_id"),
                        heading_text: optional(hit, "heading_text"),
                        heading_path: hit["heading_path"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|part| part.as_str().unwrap().to_owned())
                            .collect(),
                        snippet: text(hit, "snippet"),
                        highlights: hit["highlights"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|range| Highlight {
                                start: integer(range, "start"),
                                end: integer(range, "end"),
                            })
                            .collect(),
                        score: f64::from_bits(
                            u64::from_str_radix(hit["score_bits"].as_str().unwrap(), 16).unwrap(),
                        ),
                        citation: Citation {
                            root: RootName::require(&text(citation, "root")).unwrap(),
                            page_id: PageId::require(&text(citation, "page_id")).unwrap(),
                            heading_id: optional(citation, "heading_id"),
                            path: TreePath::require(&text(citation, "path")).unwrap(),
                            content_hash: text(citation, "content_hash"),
                            commit: optional(citation, "commit"),
                        },
                    }
                })
                .collect(),
        }
    }

    #[test]
    fn search_response_matches_the_shared_wire_golden() {
        let cases = cases();
        assert_eq!(cases.len(), 22);
        let value = &cases.iter().find(|case| case["name"] == "golden").unwrap()["value"];
        assert_eq!(
            serde_json::to_string(&SearchResponse::from(&payload(value))).unwrap(),
            wire_golden("searchResponse").to_string()
        );
    }

    #[test]
    fn embedding_a_search_response_keeps_jvm_score_bytes() {
        let cases = cases();
        assert_eq!(cases.len(), 22);
        let value = &cases.iter().find(|case| case["name"] == "golden").unwrap()["value"];
        let mut response = SearchResponse::from(&payload(value));
        let golden = serde_json::to_string(&response).unwrap();
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/search-dtos/score-embedding.tsv"
        ));
        let mut count = 0;
        for row in corpus.lines() {
            let (bits, expected) = row.split_once('\t').unwrap();
            response.hits[0].score = f64::from_bits(u64::from_str_radix(bits, 16).unwrap());
            let embedded = format!(
                "{{\"result\":{}}}",
                serde_json::to_string(&response).unwrap()
            );
            assert_eq!(
                embedded,
                format!(
                    "{{\"result\":{}}}",
                    golden.replace("\"score\":1.25", &format!("\"score\":{expected}"))
                )
            );
            count += 1;
        }
        assert_eq!(count, 1);
    }

    #[test]
    fn search_responses_match_jvm_encode_to_string_bytes() {
        let cases = cases();
        let rows: Vec<_> = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/search-dtos/oracle.tsv"
        ))
        .lines()
        .collect();
        assert_eq!(cases.len(), 22);
        assert_eq!(rows.len(), cases.len());
        for (case, row) in cases.iter().zip(rows) {
            let (name, expected) = row.split_once('\t').unwrap();
            assert_eq!(case["name"], name);
            let response = SearchResponse::from(&payload(&case["value"]));
            let actual = serde_json::to_string(&response);
            if let Some(message) = expected.strip_prefix("error:") {
                // The shared serializer omits the JVM diagnostic's final period and partial JSON suffix.
                assert_eq!(
                    actual.unwrap_err().to_string(),
                    message.strip_suffix('.').unwrap(),
                    "{name}"
                );
            } else {
                assert_eq!(actual.unwrap(), expected, "{name}");
            }
        }
    }
}
