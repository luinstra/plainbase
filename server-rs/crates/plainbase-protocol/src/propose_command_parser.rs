//! Port of `server/src/main/kotlin/com/plainbase/frameworks/protocol/ProposeCommandParser.kt`.

use indexmap::IndexSet;
use plainbase_domain::content::TreePath;
use plainbase_domain::kt;
use plainbase_domain::page::PageId;
use plainbase_domain::root::RootName;
use plainbase_domain::service::{Create, Edit, ProposeCommand};

use crate::{
    ErrorCodes, JsonText, ProposalOperationWire, ProposeChangeRequest, ProposeCommandParse,
    jvm_utf8,
};

/// Validates a decoded [`ProposeChangeRequest`] into a typed [`ProposeCommand`], or returns
/// [`ProposeCommandParse::Invalid`].
///
/// `roots` is the registry's name set, a data parameter and never a service, which is what keeps this call-free and
/// lets both propose surfaces reuse it. It is why the declared-root check lives here rather than in a route: a create
/// proposal never goes near `POST /pages`, so a route-side check would have left the two propose surfaces falling
/// through to the facade's fail-closed editable check and answering 403 `root_not_editable` for a root that does not
/// exist. It is also why a create's root is required here rather than in a schema: the MCP tool's flat input schema
/// cannot demand a field for one operation and forbid it for the other, so the rule lives in the one place both
/// surfaces pass through. An edit's root is an optional disambiguation pin, grammar-checked only: omitted, the facade
/// resolves it from the page id; named, the facade durably validates it after the authorization gate.
///
/// Every field is first converted as Kotlin's `encodeToByteArray()` writes it (an unpaired surrogate becomes `?`). That
/// is exactly Kotlin's bytes for `proposed_content` and for every message, and the same answer as Kotlin for every check
/// here: an unpaired surrogate and `?` are both non-whitespace, both fail the slug, UUID, hash and operation grammars,
/// and neither composes under NFC (the JVM corpus covers each field).
///
/// Recorded fail-closed deviation: a `target_path` holding an unpaired surrogate is refused as an invalid path, where
/// Kotlin accepts it and fails later at the first filesystem use, because Rust must never write a path the client did
/// not send (Rust would otherwise keep it as `a?.md`).
// The request keeps UTF-16 text; the conversion above is the one place it becomes Rust text.
pub fn parse_propose_command(
    request: &ProposeChangeRequest,
    roots: &IndexSet<RootName>,
) -> ProposeCommandParse {
    let proposed_content = jvm_utf8(&request.proposed_content);
    let rationale = jvm_utf8(&request.rationale);
    // Shared field validation.
    // Blank uses the JVM server's whitespace set (U+001C to U+001F count, U+0085 does not).
    if kt::is_blank(&proposed_content) {
        return ProposeCommandParse::invalid("proposed_content must not be empty");
    }
    if kt::is_blank(&rationale) {
        return ProposeCommandParse::invalid("rationale must not be blank");
    }
    match jvm_utf8(&request.operation).as_str() {
        ProposalOperationWire::EDIT => parse_edit_command(request, proposed_content, rationale),
        ProposalOperationWire::CREATE => {
            parse_create_command(request, roots, proposed_content, rationale)
        }
        _ => ProposeCommandParse::invalid("operation must be one of edit, create"),
    }
}

fn parse_edit_command(
    request: &ProposeChangeRequest,
    proposed_content: String,
    rationale: String,
) -> ProposeCommandParse {
    let raw_page_id = request.page_id.as_ref().map(jvm_utf8);
    let page_id = raw_page_id.as_deref().and_then(PageId::of);
    let base_hash = request.base_hash.as_ref().map(jvm_utf8);
    // The optional client target_path is non-authoritative; if present it must be a valid TreePath (a traversal is a
    // 400).
    let raw_target_path = request.target_path.as_ref().map(jvm_utf8);
    let client_target_path = request.target_path.as_ref().and_then(target_path_of);
    // The optional edit root pin is grammar only (`RootName::of`, not `RootName::registered`): an unregistered but
    // legal slug must not leak a root's existence before authorization. The facade durably validates it after the edit
    // check (a pin that holds no live binding answers StaleBase). A create's root stays required and registered: a
    // required authoritative field for a new page leaks nothing.
    let raw_root = request.root.as_ref().map(jvm_utf8);
    let edit_root = raw_root.as_deref().and_then(RootName::of);
    if raw_page_id.as_deref().is_none_or(kt::is_blank) {
        return ProposeCommandParse::invalid("an edit requires page_id");
    }
    let Some(page_id) = page_id else {
        return ProposeCommandParse::invalid("page_id is not a valid UUID");
    };
    let Some(base_hash) = base_hash.filter(|hash| !kt::is_blank(hash)) else {
        return ProposeCommandParse::invalid("an edit requires base_hash");
    };
    if !is_content_hash(&base_hash) {
        return ProposeCommandParse::invalid("base_hash must be the sha256:<64-hex> form");
    }
    if let (Some(raw), None) = (&raw_target_path, &client_target_path) {
        return ProposeCommandParse::invalid(format!(
            "target_path is not a valid content-relative path: '{raw}'"
        ));
    }
    // The message names the body field, not `?root=`: this pin arrives in the propose JSON, and an agent sent hunting
    // for a query string it never sent is an agent that cannot fix its request.
    if let (Some(raw), None) = (&raw_root, &edit_root) {
        return ProposeCommandParse::Invalid {
            message: format!("root must be a valid root name: '{raw}'"),
            code: ErrorCodes::INVALID_ROOT,
        };
    }
    ProposeCommandParse::Ok {
        command: ProposeCommand::Edit(Edit {
            page_id,
            base_hash,
            client_target_path,
            proposed_content: proposed_content.into_bytes(),
            rationale,
            root: edit_root,
        }),
    }
}

fn parse_create_command(
    request: &ProposeChangeRequest,
    roots: &IndexSet<RootName>,
    proposed_content: String,
    rationale: String,
) -> ProposeCommandParse {
    if request.page_id.is_some() {
        return ProposeCommandParse::invalid(
            "a create has no existing page; page_id is contradictory",
        );
    }
    if request.base_hash.is_some() {
        return ProposeCommandParse::invalid("a new page has no base; base_hash is contradictory");
    }
    // A create says where, always. An omitted root used to mean the primary root, which made forgetting the field a
    // silent relocation into it, and a proposal judged against that root's editable bit and globs: an authorization
    // decision no client should be able to reach by leaving a field out.
    let Some(raw_root) = request.root.as_ref().map(jvm_utf8) else {
        return ProposeCommandParse::Invalid {
            message: "a create requires root".to_owned(),
            code: ErrorCodes::INVALID_ROOT,
        };
    };
    // One total resolution for a wire root string: it can fail two ways (not a legal slug, or a legal slug naming no
    // registered root) and both are the same 400 `invalid_root`, on every surface that can name a root.
    let Some(root) = RootName::registered(&raw_root, roots) else {
        return ProposeCommandParse::Invalid {
            message: format!("Unknown root: '{raw_root}'"),
            code: ErrorCodes::INVALID_ROOT,
        };
    };
    let raw_target_path = request.target_path.as_ref().map(jvm_utf8);
    let Some(raw_target_path) = raw_target_path.filter(|path| !kt::is_blank(path)) else {
        return ProposeCommandParse::invalid("a create requires target_path");
    };
    // Security: the wire target_path goes through TreePath::of, so a `..`, absolute, empty or NUL path is structurally
    // unrepresentable and a traversal is a deterministic 400, never a 500 or a raw-string store.
    let Some(target_path) = request.target_path.as_ref().and_then(target_path_of) else {
        return ProposeCommandParse::invalid(format!(
            "target_path is not a valid content-relative path: '{raw_target_path}'"
        ));
    };
    ProposeCommandParse::Ok {
        command: ProposeCommand::Create(Create {
            root,
            target_path,
            proposed_content: proposed_content.into_bytes(),
            rationale,
            // The facade mints the id on this explicit-propose path (Kotlin's default null).
            page_id: None,
        }),
    }
}

/// Checks the UTF-16 text: `jvm_utf8` would rewrite a lone unit to `?` and the rewritten path would pass.
fn target_path_of(raw: &JsonText) -> Option<TreePath> {
    if raw.has_unpaired_surrogate() {
        return None;
    }
    TreePath::of(&jvm_utf8(raw))
}

/// The `sha256:` plus 64 lowercase hex content-hash shape (the citation factory form); a malformed base_hash is a 400.
// Lowercase ASCII hex only, exactly 64 digits after the prefix.
fn is_content_hash(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

#[cfg(test)]
mod tests {
    use std::fmt::Write as _;

    use super::*;
    use crate::rest_json::tests::unhex;
    use crate::{JsonText, decode_rest};

    const VALID_PAGE_ID: &str = "0197a3f2-8c4d-7e91-b3a2-4f8e9d1c6b5a";
    const VALID_BASE_HASH: &str =
        "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

    fn text(value: &str) -> JsonText {
        JsonText::from(value)
    }

    fn some(value: &str) -> Option<JsonText> {
        Some(text(value))
    }

    /// Kotlin's `req()` defaults: an edit pinned to `docs` with body and rationale.
    fn req() -> ProposeChangeRequest {
        ProposeChangeRequest {
            operation: text("edit"),
            root: some("docs"),
            page_id: None,
            base_hash: None,
            target_path: None,
            proposed_content: text("# Body"),
            rationale: text("because"),
        }
    }

    /// The registered root names the parser validates a declared create root against.
    fn roots() -> IndexSet<RootName> {
        IndexSet::from([RootName::PRIMARY, RootName::require("archive").unwrap()])
    }

    fn parse(request: &ProposeChangeRequest) -> ProposeCommandParse {
        parse_propose_command(request, &roots())
    }

    fn invalid(parse: ProposeCommandParse) -> (String, &'static str) {
        match parse {
            ProposeCommandParse::Invalid { message, code } => (message, code),
            ProposeCommandParse::Ok { command } => panic!("expected Invalid, got {command:?}"),
        }
    }

    fn invalid_message(request: &ProposeChangeRequest) -> String {
        invalid(parse(request)).0
    }

    fn edit(parse: ProposeCommandParse) -> Edit {
        match parse {
            ProposeCommandParse::Ok {
                command: ProposeCommand::Edit(edit),
            } => edit,
            other => panic!("expected an edit, got {other:?}"),
        }
    }

    fn create(parse: ProposeCommandParse) -> Create {
        match parse {
            ProposeCommandParse::Ok {
                command: ProposeCommand::Create(create),
            } => create,
            other => panic!("expected a create, got {other:?}"),
        }
    }

    fn valid_edit() -> ProposeChangeRequest {
        ProposeChangeRequest {
            page_id: some(VALID_PAGE_ID),
            base_hash: some(VALID_BASE_HASH),
            ..req()
        }
    }

    fn new_create(root: Option<&str>, target_path: Option<&str>) -> ProposeChangeRequest {
        ProposeChangeRequest {
            operation: text("create"),
            root: root.map(text),
            target_path: target_path.map(text),
            ..req()
        }
    }

    #[test]
    fn ok_edit_a_valid_edit_yields_propose_command_edit_with_the_utf_8_proposed_content_bytes() {
        let command = edit(parse(&ProposeChangeRequest {
            proposed_content: text("edited 🚀"),
            ..valid_edit()
        }));
        assert_eq!(command.proposed_content, "edited 🚀".as_bytes());
    }

    #[test]
    fn an_unknown_root_on_a_create_is_invalid_root_and_the_code_rides_on_the_parse_so_both_surfaces_answer_it()
     {
        // The check lives here and not in a route, and that is the point: a create proposal never goes near
        // `POST /pages`, so a route-side check would leave the two propose surfaces (REST and MCP) falling through to
        // the facade's fail-closed editable check, which answers 403 `root_not_editable`, a lie, because the root does
        // not exist at all. One validator, one vocabulary, three write surfaces.
        let (message, code) = invalid(parse(&new_create(Some("nosuchroot"), Some("notes/new.md"))));
        assert_eq!(code, ErrorCodes::INVALID_ROOT);
        assert!(message.contains("nosuchroot"));
    }

    #[test]
    fn an_omitted_root_on_a_create_is_invalid_root_never_a_silent_proposal_into_main() {
        // The old default was the primary root, so an agent that never learned about roots proposed into it, and had
        // its proposal judged against that root's editable bit and globs. A create says where, or it is a 400.
        let (message, code) = invalid(parse(&new_create(None, Some("notes/new.md"))));
        assert_eq!(code, ErrorCodes::INVALID_ROOT);
        assert_eq!(message, "a create requires root");
    }

    #[test]
    fn an_edit_with_no_root_still_parses_the_pin_is_optional_and_omitted_means_resolve_from_the_page_id()
     {
        edit(parse(&ProposeChangeRequest {
            root: None,
            ..valid_edit()
        }));
    }

    #[test]
    fn an_illegal_slug_root_is_the_same_invalid_root_never_a_500_a_wire_string_can_fail_two_ways_one_answer()
     {
        let (_, code) = invalid(parse(&new_create(Some("Not A Root"), Some("notes/new.md"))));
        assert_eq!(code, ErrorCodes::INVALID_ROOT);
    }

    #[test]
    fn a_create_into_a_registered_extra_root_parses_to_that_root() {
        let command = create(parse(&new_create(Some("archive"), Some("notes/new.md"))));
        assert_eq!(command.root, RootName::require("archive").unwrap());
    }

    #[test]
    fn every_other_malformed_field_keeps_its_existing_code_byte_for_byte_the_new_code_is_additive_not_a_reshape()
     {
        let (_, code) = invalid(parse(&new_create(Some("docs"), None)));
        assert_eq!(code, ErrorCodes::INVALID_PROPOSE_REQUEST);
    }

    #[test]
    fn an_edit_root_pin_is_grammar_only_here_an_unregistered_but_legal_slug_parses_no_pre_auth_leak_a_malformed_one_is_invalid_root()
     {
        // Registration is deferred to the facade after the edit check: a parser-side registry check would leak a root's
        // existence before authorization. The pin rides the command so the facade can durably validate it.
        let command = edit(parse(&ProposeChangeRequest {
            root: some("nosuchroot"),
            ..valid_edit()
        }));
        assert_eq!(command.root, Some(RootName::require("nosuchroot").unwrap()));
        let (_, code) = invalid(parse(&ProposeChangeRequest {
            root: some("Not A Root"),
            ..valid_edit()
        }));
        assert_eq!(code, ErrorCodes::INVALID_ROOT);
    }

    #[test]
    fn ok_create_a_valid_create_yields_propose_command_create_with_the_target_path_bytes() {
        let command = create(parse(&ProposeChangeRequest {
            proposed_content: text("新規"),
            ..new_create(Some("docs"), Some("notes/new.md"))
        }));
        assert_eq!(command.target_path.value(), "notes/new.md");
        assert_eq!(command.proposed_content, "新規".as_bytes());
    }

    #[test]
    fn invalid_shared_field_rows() {
        assert_eq!(
            invalid_message(&ProposeChangeRequest {
                proposed_content: text("   "),
                ..req()
            }),
            "proposed_content must not be empty"
        );
        assert_eq!(
            invalid_message(&ProposeChangeRequest {
                rationale: text("   "),
                ..req()
            }),
            "rationale must not be blank"
        );
        assert_eq!(
            invalid_message(&ProposeChangeRequest {
                operation: text("delete"),
                ..req()
            }),
            "operation must be one of edit, create"
        );
    }

    #[test]
    fn invalid_edit_rows() {
        assert_eq!(
            invalid_message(&ProposeChangeRequest {
                page_id: None,
                ..valid_edit()
            }),
            "an edit requires page_id"
        );
        assert_eq!(
            invalid_message(&ProposeChangeRequest {
                page_id: some("not-a-uuid"),
                ..valid_edit()
            }),
            "page_id is not a valid UUID"
        );
        assert_eq!(
            invalid_message(&ProposeChangeRequest {
                base_hash: None,
                ..valid_edit()
            }),
            "an edit requires base_hash"
        );
        assert_eq!(
            invalid_message(&ProposeChangeRequest {
                base_hash: some("deadbeef"),
                ..valid_edit()
            }),
            "base_hash must be the sha256:<64-hex> form"
        );
    }

    #[test]
    fn invalid_create_rows() {
        assert_eq!(
            invalid_message(&ProposeChangeRequest {
                page_id: some(VALID_PAGE_ID),
                ..new_create(Some("docs"), Some("x.md"))
            }),
            "a create has no existing page; page_id is contradictory"
        );
        assert_eq!(
            invalid_message(&ProposeChangeRequest {
                base_hash: some(VALID_BASE_HASH),
                ..new_create(Some("docs"), Some("x.md"))
            }),
            "a new page has no base; base_hash is contradictory"
        );
        assert_eq!(
            invalid_message(&new_create(Some("docs"), None)),
            "a create requires target_path"
        );
    }

    #[test]
    fn validation_precedence_preserves_the_first_invalid_field_and_exact_code_message() {
        let request = |operation: &str,
                       root: Option<&str>,
                       page_id: Option<&str>,
                       base_hash: Option<&str>,
                       target_path: Option<&str>,
                       proposed_content: &str,
                       rationale: &str| ProposeChangeRequest {
            operation: text(operation),
            root: root.map(text),
            page_id: page_id.map(text),
            base_hash: base_hash.map(text),
            target_path: target_path.map(text),
            proposed_content: text(proposed_content),
            rationale: text(rationale),
        };
        let docs = Some("docs");
        let body = "# Body";
        let why = "because";
        let escape = Some("../escape.md");
        let cases = [
            (
                request("delete", docs, None, None, None, "   ", "   "),
                ErrorCodes::INVALID_PROPOSE_REQUEST,
                "proposed_content must not be empty".to_owned(),
            ),
            (
                request("delete", docs, None, None, None, body, "   "),
                ErrorCodes::INVALID_PROPOSE_REQUEST,
                "rationale must not be blank".to_owned(),
            ),
            (
                request("delete", docs, Some("bad"), Some("bad"), escape, body, why),
                ErrorCodes::INVALID_PROPOSE_REQUEST,
                "operation must be one of edit, create".to_owned(),
            ),
            (
                request("edit", Some("Not A Root"), None, None, escape, body, why),
                ErrorCodes::INVALID_PROPOSE_REQUEST,
                "an edit requires page_id".to_owned(),
            ),
            (
                request(
                    "edit",
                    docs,
                    Some("not-a-uuid"),
                    Some("deadbeef"),
                    None,
                    body,
                    why,
                ),
                ErrorCodes::INVALID_PROPOSE_REQUEST,
                "page_id is not a valid UUID".to_owned(),
            ),
            (
                request(
                    "edit",
                    Some("Not A Root"),
                    Some(VALID_PAGE_ID),
                    None,
                    escape,
                    body,
                    why,
                ),
                ErrorCodes::INVALID_PROPOSE_REQUEST,
                "an edit requires base_hash".to_owned(),
            ),
            (
                request(
                    "edit",
                    Some("Not A Root"),
                    Some(VALID_PAGE_ID),
                    Some("deadbeef"),
                    escape,
                    body,
                    why,
                ),
                ErrorCodes::INVALID_PROPOSE_REQUEST,
                "base_hash must be the sha256:<64-hex> form".to_owned(),
            ),
            (
                request(
                    "edit",
                    Some("Not A Root"),
                    Some(VALID_PAGE_ID),
                    Some(VALID_BASE_HASH),
                    escape,
                    body,
                    why,
                ),
                ErrorCodes::INVALID_PROPOSE_REQUEST,
                "target_path is not a valid content-relative path: '../escape.md'".to_owned(),
            ),
            (
                request(
                    "create",
                    None,
                    Some(""),
                    Some(""),
                    Some("new.md"),
                    body,
                    why,
                ),
                ErrorCodes::INVALID_PROPOSE_REQUEST,
                "a create has no existing page; page_id is contradictory".to_owned(),
            ),
            (
                request("create", None, None, Some(""), Some("new.md"), body, why),
                ErrorCodes::INVALID_PROPOSE_REQUEST,
                "a new page has no base; base_hash is contradictory".to_owned(),
            ),
            (
                request("create", None, None, None, None, body, why),
                ErrorCodes::INVALID_ROOT,
                "a create requires root".to_owned(),
            ),
            (
                request("create", Some("ghost"), None, None, escape, body, why),
                ErrorCodes::INVALID_ROOT,
                "Unknown root: 'ghost'".to_owned(),
            ),
        ];
        for (request, code, message) in cases {
            assert_eq!(invalid(parse(&request)), (message, code));
        }
    }

    #[test]
    fn invalid_target_path_rows_reject_traversal_absolute_empty_segment_for_both_edit_and_create() {
        for bad in ["../escape.md", "/x.md", "a//b.md"] {
            let expected = format!("target_path is not a valid content-relative path: '{bad}'");
            // Edit: an optional client target_path that is structurally invalid is still a 400.
            assert_eq!(
                invalid_message(&ProposeChangeRequest {
                    target_path: some(bad),
                    ..valid_edit()
                }),
                expected
            );
            // Create: the required authoritative target_path.
            assert_eq!(
                invalid_message(&new_create(Some("docs"), Some(bad))),
                expected
            );
        }
    }

    #[test]
    fn command_parsing_preserves_compact_ids_roots_paths_precedence_and_utf_8_bytes() {
        let compact_id = "0197a3f28c4d7e91b3a24f8e9d1c6b5a";
        let edit_command = edit(parse_propose_command(
            &ProposeChangeRequest {
                operation: text("edit"),
                root: some("unregistered"),
                page_id: some(compact_id),
                base_hash: Some(text(&format!("sha256:{}", "a".repeat(64)))),
                target_path: some("notes/edit.md"),
                proposed_content: text("編集 🚀"),
                rationale: text("because"),
            },
            &IndexSet::from([RootName::PRIMARY]),
        ));
        assert_eq!(edit_command.page_id.value(), VALID_PAGE_ID);
        assert_eq!(
            edit_command.root.as_ref().map(RootName::value),
            Some("unregistered")
        );
        assert_eq!(
            edit_command.client_target_path.map(|path| path.value()),
            Some("notes/edit.md".to_owned())
        );
        assert_eq!(edit_command.proposed_content, "編集 🚀".as_bytes());

        let create_command = create(parse_propose_command(
            &ProposeChangeRequest {
                operation: text("create"),
                root: some("archive"),
                page_id: None,
                base_hash: None,
                target_path: some("notes/new.md"),
                proposed_content: text("新規"),
                rationale: text("because"),
            },
            &IndexSet::from([RootName::PRIMARY, RootName::require("archive").unwrap()]),
        ));
        assert_eq!(create_command.root.value(), "archive");
        assert_eq!(create_command.target_path.value(), "notes/new.md");
        assert_eq!(create_command.proposed_content, "新規".as_bytes());

        let invalid_create = invalid(parse_propose_command(
            &ProposeChangeRequest {
                operation: text("create"),
                root: some("ghost"),
                page_id: None,
                base_hash: None,
                target_path: some("../escape.md"),
                proposed_content: text("new"),
                rationale: text("because"),
            },
            &IndexSet::from([RootName::PRIMARY]),
        ));
        assert_eq!(
            invalid_create,
            ("Unknown root: 'ghost'".to_owned(), ErrorCodes::INVALID_ROOT)
        );
    }

    #[test]
    fn a_lone_surrogate_target_path_is_refused_on_edit_and_create_never_rewritten_to_a_question_mark()
     {
        // Recorded fail-closed deviation: Kotlin keeps the unpaired surrogate in the path, Rust refuses it. The
        // message shows `?` because that is the text Kotlin's response bytes carry for the same lone unit.
        let refused = "target_path is not a valid content-relative path: 'a?.md'";
        let lone = decode_rest::<ProposeChangeRequest>(
            r##"{"operation":"create","root":"docs","target_path":"a\uD800.md","proposed_content":"# Body","rationale":"because"}"##,
        )
        .expect("the lone surrogate decodes");
        assert_eq!(
            invalid(parse(&lone)),
            (refused.to_owned(), ErrorCodes::INVALID_PROPOSE_REQUEST)
        );
        let lone_edit = ProposeChangeRequest {
            target_path: Some(JsonText(
                "a".encode_utf16()
                    .chain([0xD800])
                    .chain(".md".encode_utf16())
                    .collect(),
            )),
            ..valid_edit()
        };
        assert_eq!(
            invalid(parse(&lone_edit)),
            (refused.to_owned(), ErrorCodes::INVALID_PROPOSE_REQUEST)
        );
    }

    #[test]
    fn a_paired_surrogate_target_path_is_still_accepted() {
        let command = create(parse(&new_create(Some("docs"), Some("a😀.md"))));
        assert_eq!(command.target_path.value(), "a😀.md");
    }

    /// The oracle's rendering of a string: backslash, tab, LF and CR escaped.
    fn wire(text: &str) -> String {
        text.replace('\\', "\\\\")
            .replace('\t', "\\t")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
    }

    fn bytes_hex(bytes: &[u8]) -> String {
        bytes.iter().fold(String::new(), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
    }

    fn propose_outcome(text: &str) -> String {
        let Ok(request) = decode_rest::<ProposeChangeRequest>(text) else {
            return "unparsed".to_owned();
        };
        match parse(&request) {
            ProposeCommandParse::Invalid { message, code } => {
                format!("invalid {code} {}", wire(&message))
            }
            ProposeCommandParse::Ok {
                command: ProposeCommand::Edit(edit),
            } => format!(
                "edit page={} base={} target={} content={} rationale={} root={}",
                edit.page_id.value(),
                wire(&edit.base_hash),
                edit.client_target_path
                    .map_or("null".to_owned(), |path| wire(&path.value())),
                bytes_hex(&edit.proposed_content),
                wire(&edit.rationale),
                edit.root
                    .as_ref()
                    .map_or("null".to_owned(), |root| wire(root.value())),
            ),
            ProposeCommandParse::Ok {
                command: ProposeCommand::Create(create),
            } => format!(
                "create root={} target={} content={} rationale={} page={}",
                wire(create.root.value()),
                wire(&create.target_path.value()),
                bytes_hex(&create.proposed_content),
                wire(&create.rationale),
                create.page_id.map_or("null".to_owned(), PageId::value),
            ),
        }
    }

    // Not in the Kotlin suite: Kotlin's whitespace set at every blank check, UUID and hash grammar edges, NFC and
    // traversal target paths, root grammar and registration, and every field carrying unpaired surrogates (including
    // the `?` bytes of proposed_content and the messages that quote a raw value), against the compiled Kotlin parser.
    #[test]
    fn the_jvm_propose_corpus_matches_parse_propose_command() {
        let corpus = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/request-decoding/propose.tsv"
        ));
        let mut count = 0;
        let mut deviated = 0;
        for row in corpus.lines().filter(|line| !line.starts_with('#')) {
            let (input, jvm) = row.split_once('\t').expect("input and outcome");
            let text = unhex(input);
            // Recorded deviation: a lone-surrogate target_path is refused, where the JVM writes it as `?`.
            let lone_surrogate_path = decode_rest::<ProposeChangeRequest>(&text)
                .ok()
                .and_then(|request| request.target_path)
                .filter(JsonText::has_unpaired_surrogate)
                .map(|path| jvm_utf8(&path));
            let expected = match lone_surrogate_path {
                Some(path) => {
                    deviated += 1;
                    let message =
                        format!("target_path is not a valid content-relative path: '{path}'");
                    format!(
                        "invalid {} {}",
                        ErrorCodes::INVALID_PROPOSE_REQUEST,
                        wire(&message)
                    )
                }
                None => jvm.to_owned(),
            };
            assert_eq!(propose_outcome(&text), expected, "{text:?}");
            count += 1;
        }
        assert_eq!(deviated, 4);
        assert_eq!(count, 269);
    }
}
