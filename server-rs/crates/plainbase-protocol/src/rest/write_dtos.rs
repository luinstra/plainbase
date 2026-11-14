//! Port of `server/src/main/kotlin/com/plainbase/frameworks/ktor/dto/WriteDtos.kt`.

use plainbase_domain::model::WriteOutcome;
use serde::Serialize;

use crate::{
    DecodedFields, ErrorBody, ErrorCodes, ErrorEnvelope, JsonText, RequestDto, RequestField,
    WriteConflictReason,
};

// These append-only write shapes keep inapplicable keys absent by using distinct DTOs.
// Genuinely pending values such as commit remain present as null, including on a successful save.
// A field is never removed or retyped, the conflict reason set only grows, and commit, warning, current_* and
// max_bytes are permanent.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct WrittenResponse {
    pub content_hash: String,
    pub commit: Option<String>,
}

/// Bytes are durable; content_hash is the next CAS token even when indexing or history was deferred.
/// A 200 means saved, not necessarily saved and indexed.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct WrittenButUnindexedResponse {
    pub content_hash: String,
    pub commit: Option<String>,
    pub warning: WriteWarning,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct WriteWarning {
    pub code: String,
    pub message: String,
}

/// A 202 proposal rather than an applied write. Kept separate so ordinary PUT successes gain no keys.
/// The producer supplies PENDING status and a non-null diff for every degraded agent commit.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct DegradedToProposalResponse {
    /// Always true: the discriminator a client checks before treating a PUT response as an applied write.
    pub degraded: bool,
    pub proposal_id: String,
    pub status: String,
    pub unified_diff: String,
}

impl DegradedToProposalResponse {
    pub fn new(proposal_id: String, status: String, unified_diff: String) -> Self {
        Self {
            degraded: true,
            proposal_id,
            status,
            unified_diff,
        }
    }
}

/// Create adds the minted id and published canonical URL without changing PUT's success shape.
/// The URL comes from the published index, never from the raw disk path.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct CreatedResponse {
    pub id: String,
    pub url: String,
    pub content_hash: String,
    pub commit: Option<String>,
}

/// An unpublished create has no reliable canonical URL until reconciliation, so url is present-null.
/// Sidecar slug overrides, Unicode and collision resolution can all change the eventual URL.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct CreatedButUnindexedResponse {
    pub id: String,
    pub url: Option<String>,
    pub content_hash: String,
    pub commit: Option<String>,
    pub warning: WriteWarning,
}

/// Candidates retain registry rank then root-name order from the resolver.
/// URL repeats the caller's endpoint with a root query pin; body-pinned requests instead use null.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct AmbiguousCandidate {
    pub root: String,
    pub url: Option<String>,
}

/// Nested like every REST failure because clients read error.code and error.message uniformly.
/// The sent id stays in the message and candidate URLs rather than gaining a redundant field.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct AmbiguousPageIdEnvelope {
    pub error: AmbiguousPageIdBody,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct AmbiguousPageIdBody {
    pub code: String,
    pub message: String,
    pub candidates: Vec<AmbiguousCandidate>,
}

/// Drift adds reason and current values without changing the plain error envelope.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct WriteConflictEnvelope {
    pub error: WriteConflictBody,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct WriteConflictBody {
    pub code: String,
    pub reason: String,
    pub message: String,
    pub current_content: Option<String>,
    pub current_hash: Option<String>,
    pub current_path: Option<String>,
}

/// An unsupported rename is a 422 with field, never a drift with reason or current values.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct UnsupportedEditEnvelope {
    pub error: UnsupportedEditBody,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct UnsupportedEditBody {
    pub code: String,
    pub field: String,
    pub message: String,
}

/// A 413 adds the authoritative max_bytes without mutating the plain error body.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct BodyTooLargeEnvelope {
    pub error: BodyTooLargeBody,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct BodyTooLargeBody {
    pub code: String,
    pub message: String,
    pub max_bytes: i64,
}

/// Metadata for server-owned id minting, path/slug derivation and frontmatter composition.
/// Root is required: an omission must never relocate a write or authorize it against another root.
/// Folder does not imply a root. Non-null type selects stricter typed Unicode validation; omitted/null
/// preserves legacy composition. UTF-16 survives decoding until that validation or JVM-compatible encoding.
/// Title must be nonblank at validation; slug is author intent and body is Markdown without frontmatter.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CreatePageRequest {
    pub root: JsonText,
    /// Empty or omitted means the root folder.
    pub folder: JsonText,
    pub title: JsonText,
    pub slug: Option<JsonText>,
    pub body: Option<JsonText>,
    pub r#type: Option<JsonText>,
}

impl RequestDto for CreatePageRequest {
    const FIELDS: &'static [RequestField] = &[
        RequestField::required("root"),
        RequestField::default_empty("folder"),
        RequestField::required("title"),
        RequestField::nullable("slug"),
        RequestField::nullable("body"),
        RequestField::nullable("type"),
    ];

    fn from_fields(mut fields: DecodedFields) -> Self {
        Self {
            root: fields.text("root"),
            folder: fields.text("folder"),
            title: fields.text("title"),
            slug: fields.nullable("slug"),
            body: fields.nullable("body"),
            r#type: fields.nullable("type"),
        }
    }
}

/// The actionable path is the real exclusive-create collision, not a reconstructed URL.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct PageExistsEnvelope {
    pub error: PageExistsBody,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct PageExistsBody {
    pub code: String,
    pub message: String,
    pub path: String,
}

/// Append-only warning vocabulary, separate from error codes because warnings ride success statuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WriteWarningCode;

impl WriteWarningCode {
    pub const REINDEX_DEFERRED: &str = "reindex_deferred";
}

const REINDEX_DEFERRED_MESSAGE: &str =
    "Saved to disk; search/history update deferred to next startup reconciliation.";

/// Status and compact, explicit-null JSON. Pre-pipeline request refusals belong to the route.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct WriteWire {
    pub status: u16,
    body: String,
}

impl WriteWire {
    pub fn of(status: u16, value: &impl Serialize) -> Result<Self, serde_json::Error> {
        Ok(Self {
            status,
            body: serde_json::to_string(value)?,
        })
    }

    pub fn encode(&self) -> &str {
        &self.body
    }
}

/// Invalid producer outcomes and fields reach the HTTP layer's generic 500 handler, never a panic.
#[derive(Debug, thiserror::Error)]
pub enum WriteWireError {
    #[error("{0} is a create-only outcome; PUT (toWire) never produces it")]
    CreateOnly(&'static str),
    #[error("unsupported-edit field is not an immutable identity field: '{0}'")]
    UnsupportedField(String),
    #[error(transparent)]
    Encoding(#[from] serde_json::Error),
}

/// submitted_hash hashes the exact submitted bytes with the existing content-hash definition.
pub fn to_wire(outcome: &WriteOutcome, submitted_hash: &str) -> Result<WriteWire, WriteWireError> {
    Ok(match outcome {
        WriteOutcome::Written { new_hash, commit } => WriteWire::of(
            200,
            &WrittenResponse {
                content_hash: new_hash.clone(),
                commit: commit.clone(),
            },
        )?,
        WriteOutcome::WrittenButUnindexed { new_hash, .. } => WriteWire::of(
            200,
            &WrittenButUnindexedResponse {
                content_hash: new_hash.clone(),
                commit: None,
                warning: WriteWarning {
                    code: WriteWarningCode::REINDEX_DEFERRED.to_owned(),
                    message: REINDEX_DEFERRED_MESSAGE.to_owned(),
                },
            },
        )?,
        WriteOutcome::Conflict(conflict) => {
            // A stale base hash whose disk bytes equal the submission is a retry of an applied write.
            if conflict.reason == WriteConflictReason::CONTENT_CHANGED
                && conflict.current_hash.as_deref() == Some(submitted_hash)
            {
                WriteWire::of(
                    200,
                    &WrittenResponse {
                        content_hash: submitted_hash.to_owned(),
                        commit: None,
                    },
                )?
            } else {
                // A deleted file has no current location. Keep that wire guarantee even if a producer supplies one.
                let deleted = conflict.reason == WriteConflictReason::PAGE_DELETED;
                WriteWire::of(
                    409,
                    &WriteConflictEnvelope {
                        error: WriteConflictBody {
                            code: ErrorCodes::CONFLICT.to_owned(),
                            reason: conflict.reason.clone(),
                            message: conflict_message(&conflict.reason).to_owned(),
                            current_content: conflict.current_content.clone(),
                            current_hash: conflict.current_hash.clone(),
                            current_path: if deleted {
                                None
                            } else {
                                conflict.current_path.as_ref().map(|path| path.value())
                            },
                        },
                    },
                )?
            }
        }
        WriteOutcome::UnsupportedEdit { field } => WriteWire::of(
            422,
            &UnsupportedEditEnvelope {
                error: UnsupportedEditBody {
                    code: unsupported_edit_code(field)?.to_owned(),
                    field: field.clone(),
                    message: unsupported_edit_message(field),
                },
            },
        )?,
        WriteOutcome::Unreadable { .. } => WriteWire::of(
            503,
            &ErrorEnvelope {
                error: ErrorBody {
                    code: ErrorCodes::CONTENT_UNREADABLE.to_owned(),
                    message: "The page could not be read on disk; nothing was written. Retry."
                        .to_owned(),
                },
            },
        )?,
        // Create owns these mappings. PUT's frozen mapper must fail rather than invent a new envelope.
        WriteOutcome::AlreadyExists { .. } => {
            return Err(WriteWireError::CreateOnly("AlreadyExists"));
        }
        WriteOutcome::InvalidLocation { .. } => {
            return Err(WriteWireError::CreateOnly("InvalidLocation"));
        }
        WriteOutcome::SlugConflict { .. } => {
            return Err(WriteWireError::CreateOnly("SlugConflict"));
        }
    })
}

fn conflict_message(reason: &str) -> &'static str {
    match reason {
        WriteConflictReason::PAGE_DELETED => "The page no longer exists on disk.",
        WriteConflictReason::PAGE_MOVED => "The page moved on disk since you loaded it.",
        _ => "The page changed on disk since you loaded it.",
    }
}

pub fn unsupported_edit_code(field: &str) -> Result<&'static str, WriteWireError> {
    match field {
        "id" => Ok(ErrorCodes::ID_CHANGE_UNSUPPORTED),
        "slug" => Ok(ErrorCodes::SLUG_CHANGE_UNSUPPORTED),
        "redirect_from" => Ok(ErrorCodes::REDIRECT_FROM_CHANGE_UNSUPPORTED),
        _ => Err(WriteWireError::UnsupportedField(field.to_owned())),
    }
}

fn unsupported_edit_message(field: &str) -> String {
    match field {
        "id" => "Changing id is not allowed \u{2014} page identity is immutable.".to_owned(),
        "slug" => "Changing slug is a move, not a save (deferred).".to_owned(),
        "redirect_from" => "Changing redirect_from is a move, not a save (deferred).".to_owned(),
        _ => format!("Changing {field} is not allowed."),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use plainbase_domain::content::TreePath;
    use plainbase_domain::model::Conflict;
    use serde_json::Value;

    use super::*;
    use crate::rest::*;
    use crate::rest_json::tests::{encoded_tree, rest_golden, unhex, wire_golden};

    pub(crate) fn field<T: serde::de::DeserializeOwned>(value: &Value, key: &str) -> T {
        serde_json::from_value(value[key].clone()).unwrap()
    }

    fn warning(value: &Value) -> WriteWarning {
        WriteWarning {
            code: field(value, "code"),
            message: field(value, "message"),
        }
    }

    pub(crate) fn headings(value: &Value) -> Vec<crate::HeadingDto> {
        value
            .as_array()
            .unwrap()
            .iter()
            .map(|v| crate::HeadingDto {
                id: field(v, "id"),
                level: field(v, "level"),
                text: field(v, "text"),
            })
            .collect()
    }

    pub(crate) fn node(value: &Value) -> TreeNodeDto {
        match value["type"].as_str().unwrap() {
            "folder" => TreeNodeDto::Folder(Folder {
                name: field(value, "name"),
                title: field(value, "title"),
                description: field(value, "description"),
                path: field(value, "path"),
                url: field(value, "url"),
                page_count: field(value, "page_count"),
                children: value["children"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(node)
                    .collect(),
            }),
            "page" => TreeNodeDto::Page(Page {
                id: field(value, "id"),
                title: field(value, "title"),
                slug: field(value, "slug"),
                path: field(value, "path"),
                url: field(value, "url"),
                status: field(value, "status"),
                updated: field(value, "updated"),
            }),
            "diagram" => TreeNodeDto::Diagram(Diagram {
                title: field(value, "title"),
                path: field(value, "path"),
                url: field(value, "url"),
                source_url: field(value, "source_url"),
            }),
            other => panic!("unknown fixture node {other}"),
        }
    }

    pub(crate) fn root(value: &Value) -> RootTreeDto {
        let mut root = RootTreeDto::new(
            field(value, "root"),
            field(value, "available"),
            field(value, "editable"),
            field(value, "primary"),
            node(&value["tree"]),
        );
        root.display_name = field(value, "displayName");
        if let Some(enabled) = value.get("discussionsEnabled") {
            root.discussions_enabled = enabled.as_bool().unwrap();
        }
        root
    }

    pub(crate) fn encode_dto(class: &str, v: &Value) -> String {
        macro_rules! encode {
            ($ty:ident, $v:expr, $($key:ident),+ $(,)?) => {
                serde_json::to_string(&$ty { $($key: field($v, stringify!($key))),+ }).unwrap()
            };
        }
        match class {
            "RootTreeDto" => serde_json::to_string(&root(v)).unwrap(),
            "TreeResponse" => serde_json::to_string(&TreeResponse {
                roots: v["roots"].as_array().unwrap().iter().map(root).collect(),
            })
            .unwrap(),
            "PageHtmlResponse" => {
                let c = &v["citation"];
                serde_json::to_string(&PageHtmlResponse {
                    id: field(v, "id"),
                    root: field(v, "root"),
                    path: field(v, "path"),
                    slug: field(v, "slug"),
                    url: field(v, "url"),
                    title: field(v, "title"),
                    html: field(v, "html"),
                    content_hash: field(v, "content_hash"),
                    commit: field(v, "commit"),
                    headings: headings(&v["headings"]),
                    citation: crate::CitationDto {
                        page_id: field(c, "page_id"),
                        heading_id: field(c, "heading_id"),
                        path: field(c, "path"),
                        content_hash: field(c, "content_hash"),
                        commit: field(c, "commit"),
                        uri: field(c, "uri"),
                    },
                })
                .unwrap()
            }
            "PreviewResponse" => serde_json::to_string(&PreviewResponse {
                html: field(v, "html"),
                headings: headings(&v["headings"]),
            })
            .unwrap(),
            "AssetUploadResponse" => encode!(AssetUploadResponse, v, url, path, content_hash),
            "RescanResponse" => encode!(RescanResponse, v, status, pages),
            "ReindexResponse" => encode!(ReindexResponse, v, status, pages),
            "WrittenResponse" => encode!(WrittenResponse, v, content_hash, commit),
            "WrittenButUnindexedResponse" => serde_json::to_string(&WrittenButUnindexedResponse {
                content_hash: field(v, "content_hash"),
                commit: field(v, "commit"),
                warning: warning(&v["warning"]),
            })
            .unwrap(),
            "CreatedResponse" => encode!(CreatedResponse, v, id, url, content_hash, commit),
            "CreatedButUnindexedResponse" => serde_json::to_string(&CreatedButUnindexedResponse {
                id: field(v, "id"),
                url: field(v, "url"),
                content_hash: field(v, "content_hash"),
                commit: field(v, "commit"),
                warning: warning(&v["warning"]),
            })
            .unwrap(),
            "DegradedToProposalResponse" => {
                let mut value = DegradedToProposalResponse::new(
                    field(v, "proposal_id"),
                    field(v, "status"),
                    field(v, "unified_diff"),
                );
                if let Some(degraded) = v.get("degraded") {
                    value.degraded = degraded.as_bool().unwrap();
                }
                serde_json::to_string(&value).unwrap()
            }
            "AmbiguousPageIdEnvelope" => {
                let e = &v["error"];
                serde_json::to_string(&AmbiguousPageIdEnvelope {
                    error: AmbiguousPageIdBody {
                        code: field(e, "code"),
                        message: field(e, "message"),
                        candidates: e["candidates"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|c| AmbiguousCandidate {
                                root: field(c, "root"),
                                url: field(c, "url"),
                            })
                            .collect(),
                    },
                })
                .unwrap()
            }
            "WriteConflictEnvelope" => {
                let e = &v["error"];
                serde_json::to_string(&WriteConflictEnvelope {
                    error: WriteConflictBody {
                        code: field(e, "code"),
                        reason: field(e, "reason"),
                        message: field(e, "message"),
                        current_content: field(e, "current_content"),
                        current_hash: field(e, "current_hash"),
                        current_path: field(e, "current_path"),
                    },
                })
                .unwrap()
            }
            "UnsupportedEditEnvelope" => {
                let e = &v["error"];
                serde_json::to_string(&UnsupportedEditEnvelope {
                    error: UnsupportedEditBody {
                        code: field(e, "code"),
                        field: field(e, "field"),
                        message: field(e, "message"),
                    },
                })
                .unwrap()
            }
            "BodyTooLargeEnvelope" => {
                let e = &v["error"];
                serde_json::to_string(&BodyTooLargeEnvelope {
                    error: BodyTooLargeBody {
                        code: field(e, "code"),
                        message: field(e, "message"),
                        max_bytes: field(e, "max_bytes"),
                    },
                })
                .unwrap()
            }
            "PageExistsEnvelope" => {
                let e = &v["error"];
                serde_json::to_string(&PageExistsEnvelope {
                    error: PageExistsBody {
                        code: field(e, "code"),
                        message: field(e, "message"),
                        path: field(e, "path"),
                    },
                })
                .unwrap()
            }
            other => panic!("unknown fixture DTO {other}"),
        }
    }

    fn outcome(v: &Value) -> WriteOutcome {
        match v["kind"].as_str().unwrap() {
            "written" => WriteOutcome::Written {
                new_hash: field(v, "hash"),
                commit: field(v, "commit"),
            },
            "unindexed" => WriteOutcome::WrittenButUnindexed {
                new_hash: field(v, "hash"),
                cause: field(v, "cause"),
            },
            "conflict" => WriteOutcome::Conflict(Conflict {
                reason: field(v, "reason"),
                current_content: field(v, "content"),
                current_hash: field(v, "hash"),
                current_path: v["path"]
                    .as_str()
                    .map(|path| TreePath::require(path).unwrap()),
            }),
            "unsupported" => WriteOutcome::UnsupportedEdit {
                field: field(v, "field"),
            },
            "unreadable" => WriteOutcome::Unreadable {
                cause: field(v, "cause"),
            },
            "exists" => WriteOutcome::AlreadyExists {
                path: TreePath::require(v["path"].as_str().unwrap()).unwrap(),
            },
            "invalid" => WriteOutcome::InvalidLocation {
                reason: field(v, "reason"),
            },
            "slug" => WriteOutcome::SlugConflict {
                url_path: field(v, "url"),
            },
            other => panic!("unknown fixture outcome {other}"),
        }
    }

    #[test]
    fn dto_encoding_and_put_mapping_match_the_jvm_bytes_and_errors() {
        let cases: Vec<Value> = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/rest-dtos/cases.json"
        )))
        .unwrap();
        let oracle: Vec<_> = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/rest-dtos/oracle.tsv"
        ))
        .lines()
        .filter(|line| !line.starts_with('#'))
        .collect();
        assert_eq!(cases.len(), 43);
        assert_eq!(oracle.len(), cases.len());
        for (case, expected) in cases.iter().zip(oracle) {
            let mut columns = expected.splitn(3, '\t');
            let name = columns.next().unwrap();
            assert_eq!(case["name"], name);
            let status = columns.next().unwrap();
            let expected: String = serde_json::from_str(columns.next().unwrap()).unwrap();
            if let Some(v) = case.get("outcome") {
                match to_wire(&outcome(v), case["submitted"].as_str().unwrap()) {
                    Ok(wire) => {
                        assert_eq!(wire.status.to_string(), status, "{name}");
                        assert_eq!(wire.encode(), expected, "{name}");
                    }
                    Err(error) => {
                        assert_eq!(status, "error", "{name}");
                        assert_eq!(error.to_string(), expected, "{name}");
                    }
                }
            } else {
                let shared = case
                    .get("shared")
                    .map(|key| wire_golden(key.as_str().unwrap()));
                let input = shared.as_ref().unwrap_or(&case["input"]);
                assert_eq!(
                    encode_dto(case["class"].as_str().unwrap(), input),
                    expected,
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn a_created_but_unindexed_201_carries_url_null_no_fabricated_docs_from_the_raw_path() {
        let response = CreatedButUnindexedResponse {
            id: "01900000-0000-7000-8000-000000000001".to_owned(),
            url: None,
            content_hash: format!("sha256:{}", "0".repeat(64)),
            commit: None,
            warning: WriteWarning {
                code: WriteWarningCode::REINDEX_DEFERRED.to_owned(),
                message: "deferred".to_owned(),
            },
        };
        let tree = encoded_tree(&response);
        assert!(tree.get("url").is_some_and(Value::is_null));
    }

    #[test]
    fn degraded_to_proposal_json_a_202_degraded_to_proposal_response_is_degraded_true_proposal_id_status_pending_unified_diff()
     {
        let diff = "@@ -1,1 +1,1 @@\n-old\n+new\n";
        let response = DegradedToProposalResponse::new(
            "01900000-0000-7000-9000-000000000001".to_owned(),
            crate::ProposalStatusWire::PENDING.to_owned(),
            diff.to_owned(),
        );
        assert_eq!(
            encoded_tree(&response),
            rest_golden("degraded-to-proposal.json", &[("unified_diff", diff)])
        );
    }

    #[test]
    fn create_degraded_to_proposal_json_a_202_degraded_to_proposal_response_from_post_pages_the_create_twin_same_dto()
     {
        let diff = "@@ -0,0 +1,3 @@\n+---\n+id: …\n+---\n";
        let response = DegradedToProposalResponse::new(
            "01900000-0000-7000-9000-000000000001".to_owned(),
            crate::ProposalStatusWire::PENDING.to_owned(),
            diff.to_owned(),
        );
        assert_eq!(
            encoded_tree(&response),
            rest_golden(
                "create-degraded-to-proposal.json",
                &[("unified_diff", diff)]
            )
        );
    }

    macro_rules! shared_wire {
        ($name:ident, $key:literal, $value:expr) => {
            #[test]
            fn $name() {
                let expected = wire_golden($key);
                let actual = encoded_tree(&$value);
                assert_eq!(actual, expected);
            }
        };
    }

    #[test]
    fn twelve_typed_shared_responses_match_the_jvm_bytes() {
        let cases = crate::rest::shared_fixture::encoded_cases();
        assert_eq!(cases.len(), 12);
        for (key, actual) in cases {
            assert_eq!(actual, oracle_case(&format!("shared.{key}")), "{key}");
        }
    }
    shared_wire!(
        written_response_matches_the_shared_wire_golden,
        "writtenResponse",
        crate::rest::shared_fixture::written_response()
    );
    shared_wire!(
        written_but_unindexed_response_matches_the_shared_wire_golden,
        "writtenButUnindexedResponse",
        crate::rest::shared_fixture::written_but_unindexed_response()
    );
    shared_wire!(
        degraded_to_proposal_response_matches_the_shared_wire_golden,
        "degradedToProposalResponse",
        crate::rest::shared_fixture::degraded_to_proposal_response()
    );
    shared_wire!(
        write_conflict_envelope_matches_the_shared_wire_golden,
        "writeConflictEnvelope",
        crate::rest::shared_fixture::write_conflict_envelope()
    );
    shared_wire!(
        write_conflict_envelope_deleted_matches_the_shared_wire_golden,
        "writeConflictEnvelopeDeleted",
        crate::rest::shared_fixture::write_conflict_envelope_deleted()
    );
    shared_wire!(
        unsupported_edit_envelope_matches_the_shared_wire_golden,
        "unsupportedEditEnvelope",
        crate::rest::shared_fixture::unsupported_edit_envelope()
    );
    shared_wire!(
        body_too_large_envelope_matches_the_shared_wire_golden,
        "bodyTooLargeEnvelope",
        crate::rest::shared_fixture::body_too_large_envelope()
    );
    shared_wire!(
        page_exists_envelope_matches_the_shared_wire_golden,
        "pageExistsEnvelope",
        crate::rest::shared_fixture::page_exists_envelope()
    );
    shared_wire!(
        created_response_matches_the_shared_wire_golden,
        "createdResponse",
        crate::rest::shared_fixture::created_response()
    );
    shared_wire!(
        created_but_unindexed_response_matches_the_shared_wire_golden,
        "createdButUnindexedResponse",
        crate::rest::shared_fixture::created_but_unindexed_response()
    );

    #[test]
    fn create_page_request_carries_the_clients_declared_root_multi_root_c4_and_defaults_its_other_optionals()
     {
        assert_eq!(
            crate::decode_rest::<CreatePageRequest>(&wire_golden("createPageRequest").to_string())
                .unwrap(),
            CreatePageRequest {
                root: "extra".into(),
                folder: "".into(),
                title: "Deploy Guide".into(),
                slug: None,
                body: None,
                r#type: None,
            }
        );
    }

    #[test]
    fn an_omitted_root_does_not_decode_a_create_must_say_where_the_bytes_land_and_never_be_read_as_main()
     {
        assert!(crate::decode_rest::<CreatePageRequest>(r#"{"title":"Deploy Guide"}"#).is_err());
    }

    #[test]
    fn the_actual_create_request_matches_the_existing_jvm_decoder_corpus() {
        use std::fmt::Write as _;
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/request-decoding/rest.tsv"
        ));
        let mut count = 0;
        for row in corpus
            .lines()
            .filter(|row| row.starts_with("CreatePageRequest\t"))
        {
            let columns: Vec<_> = row.split('\t').collect();
            let actual = match crate::decode_rest::<CreatePageRequest>(&unhex(columns[1])) {
                Err(_) => "refused".to_owned(),
                Ok(v) => {
                    let mut text = "ok".to_owned();
                    for field in CreatePageRequest::FIELDS {
                        let value = match field.name {
                            "root" => Some(&v.root),
                            "folder" => Some(&v.folder),
                            "title" => Some(&v.title),
                            "slug" => v.slug.as_ref(),
                            "body" => v.body.as_ref(),
                            "type" => v.r#type.as_ref(),
                            _ => unreachable!(),
                        };
                        write!(text, " {}=", field.name).unwrap();
                        if let Some(value) = value {
                            for unit in &value.0 {
                                write!(text, "{unit:04x}").unwrap();
                            }
                        } else {
                            text.push_str("null");
                        }
                    }
                    text
                }
            };
            assert_eq!(actual, columns[2], "{}", columns[1]);
            count += 1;
        }
        assert_eq!(count, 315);
    }

    #[test]
    fn the_fixtures_key_set_equals_the_covered_entry_set_31_entries_none_silently_skipped() {
        let fixture: Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../frontend/src/api/__fixtures__/wire-golden.json"
        )))
        .unwrap();
        let jvm = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../../server/src/test/kotlin/com/plainbase/frameworks/ktor/WireTypeGoldenTest.kt"
        ));
        let mut keys: std::collections::BTreeSet<_> = jvm
            .lines()
            .filter_map(|line| {
                line.strip_prefix("        \"")?
                    .split_once("\" to encoded(")
                    .map(|(key, _)| key)
            })
            .collect();
        assert_eq!(keys.len(), 29);
        let requests = jvm
            .lines()
            .find_map(|line| {
                line.trim()
                    .strip_prefix("fixture.keys shouldBe responses.keys + setOf(")
            })
            .unwrap();
        let requests: Vec<_> = requests.split('"').skip(1).step_by(2).collect();
        assert_eq!(requests.len(), 2);
        keys.extend(requests);
        assert_eq!(keys.len(), 31);
        assert_eq!(
            fixture
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect::<std::collections::BTreeSet<_>>(),
            keys
        );
    }

    #[test]
    fn the_p1b_apply_decision_core_apply_rebase_dtos_are_native_proven_disposition_of_reflection_free_round_trip()
     {
        let response = DegradedToProposalResponse::new(
            "01900000-0000-7000-9000-000000000001".to_owned(),
            "PENDING".to_owned(),
            "@@ -0,0 +1,1 @@\n+x\n".to_owned(),
        );
        let case = oracle_case("native.degraded");
        assert_eq!(serde_json::to_string(&response).unwrap(), case);
    }

    fn oracle_case(name: &str) -> String {
        let row = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/rest-dtos/oracle.tsv"
        ))
        .lines()
        .find(|line| line.split('\t').next() == Some(name))
        .unwrap();
        serde_json::from_str(row.splitn(3, '\t').nth(2).unwrap()).unwrap()
    }
}
