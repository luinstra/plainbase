//! Port of `server/src/main/kotlin/com/plainbase/frameworks/mcp/McpTools.kt`.

use serde_json::{Value, json};

/// The eleven MCP tools. `read_page` is the sole whole-file read (read_section and read_file were
/// dropped by owner decision): it returns verbatim on-disk markdown, including frontmatter, exactly
/// as `GET /api/v1/pages/{id}` does. The inventory and schemas are pinned so their advertised
/// contracts cannot drift.
#[derive(Debug)]
pub struct McpTools;

impl McpTools {
    pub const SEARCH: &str = "search";
    pub const READ_PAGE: &str = "read_page";
    pub const GET_PAGE_METADATA: &str = "get_page_metadata";
    pub const VALIDATE_LINKS: &str = "validate_links";
    pub const PROPOSE_CHANGE: &str = "propose_change";
    pub const LIST_CHANGES: &str = "list_changes";
    pub const GET_CHANGE: &str = "get_change";
    pub const LIST_DISCUSSIONS: &str = "list_discussions";
    pub const GET_DISCUSSION: &str = "get_discussion";
    pub const START_DISCUSSION: &str = "start_discussion";
    pub const ADD_COMMENT: &str = "add_comment";

    // hazard 3: Kotlin's setOf iterates in insertion order; the fixed unique inventory keeps that order.
    pub const ALL: [&str; 11] = [
        Self::SEARCH,
        Self::READ_PAGE,
        Self::GET_PAGE_METADATA,
        Self::VALIDATE_LINKS,
        Self::PROPOSE_CHANGE,
        Self::LIST_CHANGES,
        Self::GET_CHANGE,
        Self::LIST_DISCUSSIONS,
        Self::GET_DISCUSSION,
        Self::START_DISCUSSION,
        Self::ADD_COMMENT,
    ];
}

// Descriptions are surfaced to clients. The original seven tools share REST's contract;
// proposed_content is plain UTF-8 markdown, never base64.
pub const SEARCH_DESCRIPTION: &str = "Full-text search the docs (same contract as GET /api/v1/search). Returns ranked hits with snippets + citations.";
pub const READ_PAGE_DESCRIPTION: &str = "Read a page's verbatim on-disk markdown source (frontmatter header + body), same as GET /api/v1/pages/{id}.";
pub const GET_PAGE_METADATA_DESCRIPTION: &str = "A page's server-derived metadata projection (id/root/path/url/permalink/content_hash/commit/title/headings).";
pub const VALIDATE_LINKS_DESCRIPTION: &str = "The broken links + anchors on a page (same contract as GET /api/v1/pages/{id}/validate-links).";
pub const PROPOSE_CHANGE_DESCRIPTION: &str = "Propose an edit or a new page for human review. Agents propose; humans approve. Returns the new proposal id + diff.";
pub const LIST_CHANGES_DESCRIPTION: &str =
    "List every proposal, newest-first (same contract as GET /api/v1/changes).";
pub const GET_CHANGE_DESCRIPTION: &str =
    "The full detail of one proposal by id (same contract as GET /api/v1/changes/{id}).";
pub const LIST_DISCUSSIONS_DESCRIPTION: &str = "List discussions on page_id (optional root; no state, default limit 200), or in required root (optional state, default/max limit 50).";
pub const GET_DISCUSSION_DESCRIPTION: &str = "Get a discussion and a bounded comment window by id; optional root disambiguates multiple candidates (default limit 50).";
pub const START_DISCUSSION_DESCRIPTION: &str = "Start a discussion on page_id with an anchor and body; optional root disambiguates multiple candidates.";
pub const ADD_COMMENT_DESCRIPTION: &str =
    "Add a comment to a discussion by id; optional root disambiguates multiple candidates.";

// hazard 3: buildJsonObject keeps author order, including nested properties. serde_json's
// preserve_order feature keeps each insertion below, rather than sorting JSON object keys.
fn string_property(description: &str) -> Value {
    json!({"type": "string", "description": description})
}

fn enum_property(values: &[&str], description: &str) -> Value {
    json!({"type": "string", "enum": values, "description": description})
}

// hazard 14: Kotlin's maximum is Long; i64 preserves the 9_999_999_999 bound without narrowing.
fn integer_property(minimum: i32, maximum: i64, description: &str) -> Value {
    json!({"type": "integer", "minimum": minimum, "maximum": maximum, "description": description})
}

fn anchor_alternative(quote: bool, offsets: bool) -> Value {
    let mut properties = json!({
        "kind": enum_property(&[if quote { "quote" } else { "page" }], "Anchor kind."),
        "content_hash": string_property("sha256: followed by 64 lowercase hex digits.")
    });
    let mut required = vec!["kind", "content_hash"];
    if quote {
        properties["selected_text"] = string_property("Selected text, at most 16,384 UTF-8 bytes.");
        required.push("selected_text");
    }
    if offsets {
        properties["block_start"] =
            integer_property(0, 9_999_999_999, "Inclusive block start offset.");
        properties["block_end"] = integer_property(0, 9_999_999_999, "Exclusive block end offset.");
        required.extend(["block_start", "block_end"]);
    }
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false
    })
}

fn discussion_anchor_property() -> Value {
    json!({
        "description": "One page or quote anchor; client commit and capture fields are not accepted.",
        "oneOf": [
            anchor_alternative(false, false),
            anchor_alternative(true, false),
            anchor_alternative(true, true)
        ]
    })
}

// The SDK fixes type to "object". We author properties and required only; the advertised schema
// is encoded by the MCP SDK's McpJson (explicitNulls = false), so null $schema and $defs are omitted.
fn tool_schema(properties: Value, required: &[&str]) -> Value {
    json!({
        "properties": properties,
        "required": required,
        "type": "object"
    })
}

/// Canonical-shape id schema for id-taking tools.
fn id_schema(description: &str) -> Value {
    tool_schema(json!({"id": string_property(description)}), &["id"])
}

// Only id is required. A bare id in multiple roots yields ambiguous_page_id and candidate roots;
// a malformed retry slug yields invalid_root. Root names are public and reads mint no write audit,
// so this disambiguator is permitted on a connect-authenticated read.
fn page_id_schema(description: &str) -> Value {
    tool_schema(
        json!({
            "id": string_property(description),
            "root": string_property(concat!(
                "Optional root name to disambiguate an id held by more than one root; omit unless a read returned ",
                "ambiguous_page_id, which lists the candidate roots. Use the names `list` shows on the tree."
            ))
        }),
        &["id"],
    )
}

pub fn search_schema() -> Value {
    tool_schema(
        json!({
            "q": string_property("The search query (the PB-SEARCH-1 §A1 grammar)."),
            "limit": string_property("Maximum number of hits to return (optional; the server validates the range)."),
            "offset": string_property("Result offset for pagination (optional).")
        }),
        &["q"],
    )
}

pub fn read_page_schema() -> Value {
    page_id_schema("The canonical-shape page UUID.")
}

pub fn get_page_metadata_schema() -> Value {
    page_id_schema("The canonical-shape page UUID.")
}

pub fn validate_links_schema() -> Value {
    page_id_schema("The canonical-shape page UUID.")
}

pub fn get_change_schema() -> Value {
    id_schema("The canonical-shape proposal UUID.")
}

/// list_changes takes no arguments, so it advertises an empty object schema.
pub fn list_changes_schema() -> Value {
    tool_schema(json!({}), &[])
}

// Property names and the lowercase operation enum match ProposeChangeRequest's serial names so
// shared decoding validates identically to REST. A flat required list cannot express root being
// mandatory for create but optional as an edit retry pin: the description says it and the parser
// enforces it. Never default root, because omission must not select whose files and globs authorize a write.
pub fn propose_change_schema() -> Value {
    tool_schema(
        json!({
            "operation": enum_property(&["edit", "create"], "edit an existing page or create a new one."),
            "root": string_property(concat!(
                "Which document directory a CREATE lands in - REQUIRED for a create, there is no default. Optional ",
                "for an edit as a disambiguation pin: name it when the tool answers ambiguous_page_id, ",
                "otherwise omit it. Use the names `list` shows on the tree."
            )),
            "page_id": string_property("The page to edit (an edit requires it; a create omits it)."),
            "base_hash": string_property("The sha256:<64-hex> content hash you edited against (an edit requires it)."),
            "target_path": string_property("A create's content-relative path (required for create); optional for an edit."),
            "proposed_content": string_property("The full UTF-8 markdown source of the page after your edit (frontmatter header + body)."),
            "rationale": string_property("A short human-readable reason for the change.")
        }),
        &["operation", "proposed_content", "rationale"],
    )
}

pub fn list_discussions_schema() -> Value {
    tool_schema(
        json!({
            "page_id": string_property("Optional page id; when present, selects page mode and forbids state."),
            "root": string_property("Required without page_id; optional root retry pin with page_id."),
            "state": enum_property(
                &["page_level", "exact", "moved", "ambiguous", "changed", "orphaned", "unavailable", "unreadable", "incomplete"],
                "Optional root-mode state filter; forbidden with page_id."
            ),
            "cursor": string_property("Exclusive canonical discussion id cursor."),
            "limit": integer_property(1, 200, "Page default/max 200; root default/max 50.")
        }),
        &[],
    )
}

pub fn get_discussion_schema() -> Value {
    tool_schema(
        json!({
            "id": string_property("Canonical lowercase UUIDv7 discussion id."),
            "root": string_property("Optional root retry pin."),
            "cursor": string_property("Exclusive canonical comment id cursor."),
            "limit": integer_property(1, 50, "Comment window size, default 50.")
        }),
        &["id"],
    )
}

pub fn start_discussion_schema() -> Value {
    tool_schema(
        json!({
            "page_id": string_property("Canonical page id."),
            "root": string_property("Optional root retry pin."),
            "anchor": discussion_anchor_property(),
            "body": string_property("Discussion body, 1 to 65,536 UTF-8 bytes and nonblank.")
        }),
        &["page_id", "anchor", "body"],
    )
}

pub fn add_comment_schema() -> Value {
    tool_schema(
        json!({
            "id": string_property("Canonical lowercase UUIDv7 discussion id."),
            "root": string_property("Optional root retry pin."),
            "body": string_property("Comment body, 1 to 65,536 UTF-8 bytes and nonblank.")
        }),
        &["id", "body"],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    const SCHEMAS: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/mcp/schemas.tsv"
    ));

    fn advertised(name: &str) -> (&'static str, Value) {
        match name {
            McpTools::SEARCH => (SEARCH_DESCRIPTION, search_schema()),
            McpTools::READ_PAGE => (READ_PAGE_DESCRIPTION, read_page_schema()),
            McpTools::GET_PAGE_METADATA => {
                (GET_PAGE_METADATA_DESCRIPTION, get_page_metadata_schema())
            }
            McpTools::VALIDATE_LINKS => (VALIDATE_LINKS_DESCRIPTION, validate_links_schema()),
            McpTools::PROPOSE_CHANGE => (PROPOSE_CHANGE_DESCRIPTION, propose_change_schema()),
            McpTools::LIST_CHANGES => (LIST_CHANGES_DESCRIPTION, list_changes_schema()),
            McpTools::GET_CHANGE => (GET_CHANGE_DESCRIPTION, get_change_schema()),
            McpTools::LIST_DISCUSSIONS => (LIST_DISCUSSIONS_DESCRIPTION, list_discussions_schema()),
            McpTools::GET_DISCUSSION => (GET_DISCUSSION_DESCRIPTION, get_discussion_schema()),
            McpTools::START_DISCUSSION => (START_DISCUSSION_DESCRIPTION, start_discussion_schema()),
            McpTools::ADD_COMMENT => (ADD_COMMENT_DESCRIPTION, add_comment_schema()),
            _ => panic!("unknown tool: {name}"),
        }
    }

    #[test]
    fn the_tool_surface_has_the_seven_existing_and_four_discussion_tools() {
        let inventory: Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/mcp/inventory.json"
        )))
        .unwrap();
        assert_eq!(inventory["names"].as_array().unwrap().len(), 11);
        assert_eq!(inventory["absent"].as_array().unwrap().len(), 12);
        assert_eq!(
            serde_json::to_value(McpTools::ALL).unwrap(),
            inventory["names"]
        );
        for absent in inventory["absent"].as_array().unwrap() {
            assert!(!McpTools::ALL.contains(&absent.as_str().unwrap()));
        }
        // Literals copied from McpSurfaceTest, independent of McpTools.kt and the schema oracle.
        let page_schema = frozen_schema(
            r#"{
                "id":{"type":"string","description":"The canonical-shape page UUID."},
                "root":{"type":"string","description":"Optional root name to disambiguate an id held by more than one root; omit unless a read returned ambiguous_page_id, which lists the candidate roots. Use the names `list` shows on the tree."}
            }"#,
            &["id"],
        );
        let old_schemas = [
            (
                "search",
                frozen_schema(
                    r#"{
                "q":{"type":"string","description":"The search query (the PB-SEARCH-1 §A1 grammar)."},
                "limit":{"type":"string","description":"Maximum number of hits to return (optional; the server validates the range)."},
                "offset":{"type":"string","description":"Result offset for pagination (optional)."}
            }"#,
                    &["q"],
                ),
            ),
            ("read_page", page_schema.clone()),
            ("get_page_metadata", page_schema.clone()),
            ("validate_links", page_schema),
            (
                "propose_change",
                frozen_schema(
                    r#"{
                "operation":{"type":"string","enum":["edit","create"],"description":"edit an existing page or create a new one."},
                "root":{"type":"string","description":"Which document directory a CREATE lands in - REQUIRED for a create, there is no default. Optional for an edit as a disambiguation pin: name it when the tool answers ambiguous_page_id, otherwise omit it. Use the names `list` shows on the tree."},
                "page_id":{"type":"string","description":"The page to edit (an edit requires it; a create omits it)."},
                "base_hash":{"type":"string","description":"The sha256:<64-hex> content hash you edited against (an edit requires it)."},
                "target_path":{"type":"string","description":"A create's content-relative path (required for create); optional for an edit."},
                "proposed_content":{"type":"string","description":"The full UTF-8 markdown source of the page after your edit (frontmatter header + body)."},
                "rationale":{"type":"string","description":"A short human-readable reason for the change."}
            }"#,
                    &["operation", "proposed_content", "rationale"],
                ),
            ),
            ("list_changes", frozen_schema("{}", &[])),
            (
                "get_change",
                frozen_schema(
                    r#"{"id":{"type":"string","description":"The canonical-shape proposal UUID."}}"#,
                    &["id"],
                ),
            ),
        ];
        for (name, expected) in old_schemas {
            assert_eq!(advertised(name).1, expected, "{name}");
        }
    }

    // McpSurfaceTest's frozenSchema: a ToolSchema with only properties and required set, as McpJson
    // advertises it. Value equality ignores key order, like Kotlin's JsonObject equality.
    fn frozen_schema(properties: &str, required: &[&str]) -> Value {
        json!({
            "properties": serde_json::from_str::<Value>(properties).unwrap(),
            "required": required,
            "type": "object"
        })
    }

    #[test]
    fn should_advertise_bounded_closed_discussion_schemas_over_list_tools() {
        let list = advertised(McpTools::LIST_DISCUSSIONS).1;
        let props = list["properties"].as_object().unwrap();
        let keys: BTreeSet<&str> = props.keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            BTreeSet::from(["page_id", "root", "state", "cursor", "limit"])
        );
        assert_eq!(props["limit"]["minimum"], 1);
        assert_eq!(props["limit"]["maximum"], 200);
        assert_eq!(list["required"], json!([]));
        assert_eq!(
            advertised(McpTools::GET_DISCUSSION).1["required"],
            json!(["id"])
        );
        assert_eq!(
            advertised(McpTools::START_DISCUSSION).1["required"],
            json!(["page_id", "anchor", "body"])
        );
        assert_eq!(
            advertised(McpTools::ADD_COMMENT).1["required"],
            json!(["id", "body"])
        );
        let start = advertised(McpTools::START_DISCUSSION).1;
        let alternatives = start["properties"]["anchor"]["oneOf"].as_array().unwrap();
        assert_eq!(alternatives.len(), 3);
        for alternative in alternatives {
            assert_eq!(alternative["additionalProperties"], false);
        }
        assert_eq!(alternatives[2]["properties"]["block_start"]["minimum"], 0);
    }

    // Rust-only byte pin against the McpJson oracle beside schemas.tsv (see its regenerate.sh).
    #[test]
    fn every_schema_and_description_matches_jvm_bytes_in_inventory_order() {
        assert_eq!(SCHEMAS.lines().count(), 11);
        for (name, row) in McpTools::ALL.into_iter().zip(SCHEMAS.lines()) {
            let mut fields = row.splitn(3, '\t');
            assert_eq!(fields.next().unwrap(), name);
            let (description, schema) = advertised(name);
            assert_eq!(description, fields.next().unwrap(), "{name}");
            assert_eq!(schema.to_string(), fields.next().unwrap(), "{name}");
        }
    }
}
