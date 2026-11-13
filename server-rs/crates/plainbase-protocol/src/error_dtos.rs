//! Port of `server/src/main/kotlin/com/plainbase/frameworks/protocol/ErrorDtos.kt`.

use serde::{Deserialize, Serialize};

/// Frozen, append-only error-code vocabulary. Numeric prefixes document REST mappings.
pub struct ErrorCodes;

impl ErrorCodes {
    // Private companion refusals never include peer-supplied values or capabilities in messages.
    pub const LOCAL_PROTOCOL_INVALID: &str = "local_protocol_invalid";
    pub const LOCAL_CAPABILITY_REFUSED: &str = "local_capability_refused";
    pub const LOCAL_CONTENT_UNSUPPORTED: &str = "local_content_unsupported";

    /// 503: admission is closed while admitted call jobs drain.
    pub const SERVER_SHUTTING_DOWN: &str = "server_shutting_down";
    /// 404: a canonical-shape-valid ID of any version is absent, or a by-path is unknown.
    pub const PAGE_NOT_FOUND: &str = "page_not_found";
    /// 410: a retired binding says this root deleted the ID, unlike an ID never owned here.
    /// Retirement is not permanent: the same root/path can reclaim the ID, so send no-store.
    /// Citations can distinguish a deleted document from an invented identity.
    pub const PAGE_RETIRED: &str = "page_retired";
    /// 400: canonical-shape grammar decides, never a lenient UUID library.
    pub const INVALID_PAGE_ID: &str = "invalid_page_id";
    /// 404: unknown asset, browse path or API endpoint; never serve the SPA shell.
    pub const NOT_FOUND: &str = "not_found";
    /// 400: traversal or malformed percent-encoding.
    pub const INVALID_PATH: &str = "invalid_path";
    /// 500: uncaught server error, appended to the vocabulary.
    pub const INTERNAL_ERROR: &str = "internal_error";
    /// 400: search grammar violation; the message names the violated rule.
    pub const INVALID_QUERY: &str = "invalid_query";
    /// 503: reserved so a future out-of-process engine appends no new vocabulary.
    /// The embedded engine is in-process, cannot be unreachable, and never emits it.
    pub const SEARCH_UNAVAILABLE: &str = "search_unavailable";
    /// 409: reindex already running. The code is frozen; its admin response shape is not.
    pub const REINDEX_IN_FLIGHT: &str = "reindex_in_flight";

    /// 409: save base hash differs from disk; the envelope carries reason and current values.
    pub const CONFLICT: &str = "conflict";
    /// 422: body ID differs from path or current ID; identities are immutable.
    pub const ID_CHANGE_UNSUPPORTED: &str = "id_change_unsupported";
    /// 422: a slug change is a move, never a side effect of saving.
    pub const SLUG_CHANGE_UNSUPPORTED: &str = "slug_change_unsupported";
    /// 422: a redirect alias change is a move, never a side effect of saving.
    pub const REDIRECT_FROM_CHANGE_UNSUPPORTED: &str = "redirect_from_change_unsupported";
    /// 503: disk unreadable at CAS time; retryable and nothing written.
    pub const CONTENT_UNREADABLE: &str = "content_unreadable";
    /// 400: If-Match missing, malformed or not sha256 plus 64 hex digits.
    pub const INVALID_BASE_HASH: &str = "invalid_base_hash";
    /// 413: request exceeds the write limit; the body carries authoritative max_bytes.
    pub const BODY_TOO_LARGE: &str = "body_too_large";
    /// 400: body ended before declared Content-Length.
    pub const INVALID_REQUEST_BODY: &str = "invalid_request_body";
    /// 415: unsupported media for Markdown, login, setup, reset consume or companion challenge.
    pub const UNSUPPORTED_MEDIA_TYPE: &str = "unsupported_media_type";
    /// 409: create path already exists; nothing written, and the body carries the path.
    pub const PAGE_EXISTS: &str = "page_exists";
    /// 400: invalid create JSON, required root/title, title/slug controls, folder, or non-null type
    /// that is blank, contains disallowed typed Unicode or claims a reserved filename.
    pub const INVALID_CREATE_REQUEST: &str = "invalid_create_request";
    /// 409: another page owns the requested canonical URL; nothing written, body carries the URL.
    pub const SLUG_CONFLICT: &str = "slug_conflict";
    /// 400: asset filename missing, blank, invalid or containing controls.
    pub const INVALID_ASSET_REQUEST: &str = "invalid_asset_request";

    /// 503 with long Retry-After: a root is not serving after disk/watcher/boot/config loss.
    /// A 404 would tell agents to drop citations for content that is coming back. No write occurred.
    /// Recovery requires an operator to restore the root and restart, hence the long retry window.
    pub const ROOT_UNAVAILABLE: &str = "root_unavailable";
    /// 503 with short Retry-After: a durable binding exists but its bytes are not witnessed.
    /// This is one page in limbo, neither present nor proven deleted, in a possibly healthy root.
    /// Reporting root loss sends operators to remount a healthy disk; a 404 drops valid citations.
    /// A new witness self-heals without operator action, hence the short retry window.
    pub const ABSENCE_UNVERIFIED: &str = "absence_unverified";
    /// 403: editable=false refuses page mutations in every auth mode.
    pub const ROOT_NOT_EDITABLE: &str = "root_not_editable";
    /// 403: configured-disabled discussions refuse writes and preview even with auth off.
    pub const DISCUSSIONS_DISABLED: &str = "discussions_disabled";
    pub const DISCUSSIONS_UNSUPPORTED: &str = "discussions_unsupported";

    // Discussion transport grammar and selection refusals.
    pub const INVALID_UTF8: &str = "invalid_utf8";
    pub const ANCHOR_TOO_LARGE: &str = "anchor_too_large";
    pub const COMMENT_EMPTY: &str = "comment_empty";
    pub const COMMENT_TOO_LARGE: &str = "comment_too_large";
    pub const DISCUSSION_NOT_FOUND: &str = "discussion_not_found";
    pub const COMMENT_NOT_FOUND: &str = "comment_not_found";
    pub const AMBIGUOUS_DISCUSSION_ID: &str = "ambiguous_discussion_id";
    /// 400: illegal or unconfigured root name.
    pub const INVALID_ROOT: &str = "invalid_root";
    /// 409 REST / 300 permalink: multiple roots hold a bare ID, so the server cannot choose.
    /// Candidate roots and per-root URLs let callers retry with a root. The contract predates
    /// real duplicate rows and was originally exercised only through fakes under UNIQUE(id).
    pub const AMBIGUOUS_PAGE_ID: &str = "ambiguous_page_id";

    /// 401: gated route requires authentication for absent/anonymous credentials with auth on.
    pub const UNAUTHORIZED: &str = "unauthorized";
    /// 403: authenticated role lacks permission for the action.
    pub const FORBIDDEN: &str = "forbidden";
    /// 421: bearer or cookie on insecure transport is refused before being honored.
    pub const TRANSPORT_INSECURE: &str = "transport_insecure";
    /// 400: malformed login/setup/reset/change body, including missing or blank fields.
    pub const INVALID_AUTH_REQUEST: &str = "invalid_auth_request";
    /// 401: wrong password/username and disabled users share an answer to avoid an oracle.
    pub const INVALID_CREDENTIALS: &str = "invalid_credentials";
    /// 403: cookie-auth mutation has missing or wrong X-CSRF-Token synchronizer token.
    pub const CSRF_FAILED: &str = "csrf_failed";
    /// 403: present Origin/Referer is cross-origin; fail closed when present.
    pub const CROSS_ORIGIN: &str = "cross_origin";
    /// 400: setup/reset token unknown, consumed or expired; single-use consume failed.
    pub const SETUP_TOKEN_INVALID: &str = "setup_token_invalid";
    /// 429: per-IP or per-IP/username login backoff applies; retry later.
    pub const RATE_LIMITED: &str = "rate_limited";
    /// 409: username already exists.
    pub const USERNAME_EXISTS: &str = "username_exists";
    /// 400: trusted proxy passed secret/transport gates but identity headers are malformed.
    /// This signals operator misconfiguration, never 401; name the problem, never its value.
    pub const INVALID_PROXY_IDENTITY: &str = "invalid_proxy_identity";

    /// 400: edit base hash drifted or target vanished; nothing persisted.
    pub const STALE_BASE: &str = "stale_base";
    /// 400: missing/blank/contradictory propose fields, empty content, unknown operation, JSON or
    /// UTF-8 errors, traversal target path, or client path differing from the resolved page path.
    pub const INVALID_PROPOSE_REQUEST: &str = "invalid_propose_request";
    /// 409: reject/decision targets a terminal or in-flight proposal; no state change.
    pub const NOT_PENDING: &str = "not_pending";
    /// 409: apply disk drift is rebasable; ConflictedResponse carries current_hash, unlike not_pending.
    pub const CONFLICTED: &str = "conflicted";
    /// 422: terminal edit apply failure or deleted rebase target; message is stable and non-leaking.
    pub const APPLY_FAILED: &str = "apply_failed";
    /// 400: patcher refused create content, including an agent-supplied ID; server must mint it.
    pub const INVALID_CREATE_CONTENT: &str = "invalid_create_content";
    /// 409: rebase target is not CONFLICTED; distinct from not_pending.
    pub const NOT_CONFLICTED: &str = "not_conflicted";
    /// 421: managed desktop request lacks exactly the actual bound Host authority.
    pub const MANAGED_HOST_REFUSED: &str = "managed_host_refused";
    /// 503: admission waits for durable promotion and retirement of the reviewed pending launch.
    pub const SERVER_STARTING: &str = "server_starting";
}

/// Frozen uniform error envelope: {"error":{"code":...,"message":...}}.
// hazard 13: serde derives replace the generated kotlinx serializers with the same keys,
// order and unknown-key refusal. A duplicate key (last wins) and a lone-surrogate escape
// decode in Kotlin and fail here; production only encodes this type.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ErrorEnvelope {
    pub error: ErrorBody,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ErrorBody {
    // Declaration order is the wire key order: code before message, as in the Kotlin data class.
    pub code: String,
    pub message: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn envelope(code: &str, message: &str) -> ErrorEnvelope {
        ErrorEnvelope {
            error: ErrorBody {
                code: code.to_owned(),
                message: message.to_owned(),
            },
        }
    }

    fn golden_matches(fixture: &str, code: &str, message: &str) {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../server/src/test/resources/golden/rest")
            .join(fixture);
        let expected: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let encoded = serde_json::to_string(&envelope(code, message)).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&encoded).unwrap(),
            expected
        );
        assert_eq!(
            serde_json::from_str::<ErrorEnvelope>(&encoded).unwrap(),
            envelope(code, message)
        );
    }

    // Shared server/frontend transcription fixture, separate from the frozen REST contract goldens.
    #[test]
    fn error_envelope_matches_the_shared_wire_golden() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../frontend/src/api/__fixtures__/wire-golden.json");
        let fixture: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let actual =
            serde_json::to_value(envelope(ErrorCodes::PAGE_NOT_FOUND, "No page with that id"))
                .unwrap();
        assert_eq!(actual, fixture["errorEnvelope"]);
    }

    #[test]
    fn error_invalid_propose_request_json_the_400_invalid_propose_request_envelope() {
        golden_matches(
            "error-invalid-propose-request.json",
            ErrorCodes::INVALID_PROPOSE_REQUEST,
            "an edit requires page_id",
        );
    }

    #[test]
    fn error_stale_base_json_the_400_stale_base_envelope() {
        golden_matches(
            "error-stale-base.json",
            ErrorCodes::STALE_BASE,
            "The base you proposed against is no longer current; re-read the page and re-propose.",
        );
    }

    #[test]
    fn error_not_pending_json_the_409_not_pending_envelope() {
        golden_matches(
            "error-not-pending.json",
            ErrorCodes::NOT_PENDING,
            "Change 01900000-0000-7000-9000-000000000001 is no longer pending",
        );
    }

    #[test]
    fn error_not_found_json_the_404_not_found_envelope_reuses_error_codes_not_found() {
        golden_matches(
            "error-not-found.json",
            ErrorCodes::NOT_FOUND,
            "No change with id 01900000-0000-7000-9000-000000000099",
        );
    }

    #[test]
    fn apply_not_pending_json_the_409_not_pending_envelope_the_double_approve_loser_already_terminal()
     {
        golden_matches(
            "apply-not-pending.json",
            ErrorCodes::NOT_PENDING,
            "Change 01900000-0000-7000-9000-000000000001 is no longer pending",
        );
    }

    #[test]
    fn apply_failed_json_the_422_apply_failed_envelope_stable_unreadable_message_no_raw_cause() {
        golden_matches("apply-failed.json", ErrorCodes::APPLY_FAILED, "unreadable");
    }

    #[test]
    fn apply_not_found_json_the_404_not_found_envelope_apply_of_an_unknown_id() {
        golden_matches(
            "apply-not-found.json",
            ErrorCodes::NOT_FOUND,
            "No change with id 01900000-0000-7000-9000-000000000099",
        );
    }

    #[test]
    fn invalid_create_content_json_the_400_invalid_create_content_envelope_a_create_blob_the_patcher_refused()
     {
        golden_matches(
            "invalid-create-content.json",
            ErrorCodes::INVALID_CREATE_CONTENT,
            "a create proposal must not supply its own frontmatter id; the server mints it",
        );
    }

    #[test]
    fn rebase_not_conflicted_json_the_409_not_conflicted_envelope() {
        golden_matches(
            "rebase-not-conflicted.json",
            ErrorCodes::NOT_CONFLICTED,
            "Change 01900000-0000-7000-9000-000000000001 is not in a conflicted state",
        );
    }

    #[test]
    fn rebase_gone_json_the_422_apply_failed_envelope_for_a_deleted_rebase_target() {
        golden_matches(
            "rebase-gone.json",
            ErrorCodes::APPLY_FAILED,
            "target page was deleted; rebase is impossible",
        );
    }

    #[test]
    fn all_error_codes_match_the_kotlin_vocabulary() {
        let constants = [
            ("LOCAL_PROTOCOL_INVALID", ErrorCodes::LOCAL_PROTOCOL_INVALID),
            (
                "LOCAL_CAPABILITY_REFUSED",
                ErrorCodes::LOCAL_CAPABILITY_REFUSED,
            ),
            (
                "LOCAL_CONTENT_UNSUPPORTED",
                ErrorCodes::LOCAL_CONTENT_UNSUPPORTED,
            ),
            ("SERVER_SHUTTING_DOWN", ErrorCodes::SERVER_SHUTTING_DOWN),
            ("PAGE_NOT_FOUND", ErrorCodes::PAGE_NOT_FOUND),
            ("PAGE_RETIRED", ErrorCodes::PAGE_RETIRED),
            ("INVALID_PAGE_ID", ErrorCodes::INVALID_PAGE_ID),
            ("NOT_FOUND", ErrorCodes::NOT_FOUND),
            ("INVALID_PATH", ErrorCodes::INVALID_PATH),
            ("INTERNAL_ERROR", ErrorCodes::INTERNAL_ERROR),
            ("INVALID_QUERY", ErrorCodes::INVALID_QUERY),
            ("SEARCH_UNAVAILABLE", ErrorCodes::SEARCH_UNAVAILABLE),
            ("REINDEX_IN_FLIGHT", ErrorCodes::REINDEX_IN_FLIGHT),
            ("CONFLICT", ErrorCodes::CONFLICT),
            ("ID_CHANGE_UNSUPPORTED", ErrorCodes::ID_CHANGE_UNSUPPORTED),
            (
                "SLUG_CHANGE_UNSUPPORTED",
                ErrorCodes::SLUG_CHANGE_UNSUPPORTED,
            ),
            (
                "REDIRECT_FROM_CHANGE_UNSUPPORTED",
                ErrorCodes::REDIRECT_FROM_CHANGE_UNSUPPORTED,
            ),
            ("CONTENT_UNREADABLE", ErrorCodes::CONTENT_UNREADABLE),
            ("INVALID_BASE_HASH", ErrorCodes::INVALID_BASE_HASH),
            ("BODY_TOO_LARGE", ErrorCodes::BODY_TOO_LARGE),
            ("INVALID_REQUEST_BODY", ErrorCodes::INVALID_REQUEST_BODY),
            ("UNSUPPORTED_MEDIA_TYPE", ErrorCodes::UNSUPPORTED_MEDIA_TYPE),
            ("PAGE_EXISTS", ErrorCodes::PAGE_EXISTS),
            ("INVALID_CREATE_REQUEST", ErrorCodes::INVALID_CREATE_REQUEST),
            ("SLUG_CONFLICT", ErrorCodes::SLUG_CONFLICT),
            ("INVALID_ASSET_REQUEST", ErrorCodes::INVALID_ASSET_REQUEST),
            ("ROOT_UNAVAILABLE", ErrorCodes::ROOT_UNAVAILABLE),
            ("ABSENCE_UNVERIFIED", ErrorCodes::ABSENCE_UNVERIFIED),
            ("ROOT_NOT_EDITABLE", ErrorCodes::ROOT_NOT_EDITABLE),
            ("DISCUSSIONS_DISABLED", ErrorCodes::DISCUSSIONS_DISABLED),
            (
                "DISCUSSIONS_UNSUPPORTED",
                ErrorCodes::DISCUSSIONS_UNSUPPORTED,
            ),
            ("INVALID_UTF8", ErrorCodes::INVALID_UTF8),
            ("ANCHOR_TOO_LARGE", ErrorCodes::ANCHOR_TOO_LARGE),
            ("COMMENT_EMPTY", ErrorCodes::COMMENT_EMPTY),
            ("COMMENT_TOO_LARGE", ErrorCodes::COMMENT_TOO_LARGE),
            ("DISCUSSION_NOT_FOUND", ErrorCodes::DISCUSSION_NOT_FOUND),
            ("COMMENT_NOT_FOUND", ErrorCodes::COMMENT_NOT_FOUND),
            (
                "AMBIGUOUS_DISCUSSION_ID",
                ErrorCodes::AMBIGUOUS_DISCUSSION_ID,
            ),
            ("INVALID_ROOT", ErrorCodes::INVALID_ROOT),
            ("AMBIGUOUS_PAGE_ID", ErrorCodes::AMBIGUOUS_PAGE_ID),
            ("UNAUTHORIZED", ErrorCodes::UNAUTHORIZED),
            ("FORBIDDEN", ErrorCodes::FORBIDDEN),
            ("TRANSPORT_INSECURE", ErrorCodes::TRANSPORT_INSECURE),
            ("INVALID_AUTH_REQUEST", ErrorCodes::INVALID_AUTH_REQUEST),
            ("INVALID_CREDENTIALS", ErrorCodes::INVALID_CREDENTIALS),
            ("CSRF_FAILED", ErrorCodes::CSRF_FAILED),
            ("CROSS_ORIGIN", ErrorCodes::CROSS_ORIGIN),
            ("SETUP_TOKEN_INVALID", ErrorCodes::SETUP_TOKEN_INVALID),
            ("RATE_LIMITED", ErrorCodes::RATE_LIMITED),
            ("USERNAME_EXISTS", ErrorCodes::USERNAME_EXISTS),
            ("INVALID_PROXY_IDENTITY", ErrorCodes::INVALID_PROXY_IDENTITY),
            ("STALE_BASE", ErrorCodes::STALE_BASE),
            (
                "INVALID_PROPOSE_REQUEST",
                ErrorCodes::INVALID_PROPOSE_REQUEST,
            ),
            ("NOT_PENDING", ErrorCodes::NOT_PENDING),
            ("CONFLICTED", ErrorCodes::CONFLICTED),
            ("APPLY_FAILED", ErrorCodes::APPLY_FAILED),
            ("INVALID_CREATE_CONTENT", ErrorCodes::INVALID_CREATE_CONTENT),
            ("NOT_CONFLICTED", ErrorCodes::NOT_CONFLICTED),
            ("MANAGED_HOST_REFUSED", ErrorCodes::MANAGED_HOST_REFUSED),
            ("SERVER_STARTING", ErrorCodes::SERVER_STARTING),
        ];
        let source = include_str!(
            "../../../../server/src/main/kotlin/com/plainbase/frameworks/protocol/ErrorDtos.kt"
        );
        let expected: Vec<_> = source
            .lines()
            .filter_map(|line| {
                let declaration = line.trim().strip_prefix("const val ")?;
                let (name, value) = declaration.split_once(": String = \"")?;
                Some((name, value.strip_suffix('"').unwrap()))
            })
            .collect();
        assert_eq!(constants.as_slice(), expected);
    }

    #[test]
    fn error_envelope_requires_non_null_fields_and_rejects_unknown_fields() {
        for invalid in [
            r#"{}"#,
            r#"{"error":null}"#,
            r#"{"error":{"code":"x"}}"#,
            r#"{"error":{"message":"x"}}"#,
            r#"{"error":{"code":null,"message":"x"}}"#,
            r#"{"error":{"code":"x","message":null}}"#,
            r#"{"error":{"code":7,"message":"x"}}"#,
            r#"{"error":{"code":"x","message":"x","extra":true}}"#,
            r#"{"error":{"code":"x","message":"x"},"extra":true}"#,
        ] {
            assert!(
                serde_json::from_str::<ErrorEnvelope>(invalid).is_err(),
                "{invalid}"
            );
        }
    }

    #[test]
    fn error_encoding_matches_jvm_bytes_for_order_and_escaping() {
        let controls: String = (0_u8..32).map(char::from).collect();
        let messages = [
            "",
            "quote\" backslash\\ slash/",
            "\u{8}\t\n\u{c}\r\0\u{1}\u{1f}",
            "<>&=' / café 編集 😀 \u{7f}\u{85}\u{2028}\u{2029}",
            &controls,
        ];
        // Byte expectations from the compiled Kotlin ErrorEnvelope serializer and RestJson 1.11.0.
        let expected = [
            r##"{"error":{"code":"code\"\\\n","message":""}}"##,
            r##"{"error":{"code":"code\"\\\n","message":"quote\" backslash\\ slash/"}}"##,
            r##"{"error":{"code":"code\"\\\n","message":"\b\t\n\f\r\u0000\u0001\u001f"}}"##,
            r##"{"error":{"code":"code\"\\\n","message":"<>&=' / café 編集 😀   "}}"##,
            r##"{"error":{"code":"code\"\\\n","message":"\u0000\u0001\u0002\u0003\u0004\u0005\u0006\u0007\b\t\n\u000b\f\r\u000e\u000f\u0010\u0011\u0012\u0013\u0014\u0015\u0016\u0017\u0018\u0019\u001a\u001b\u001c\u001d\u001e\u001f"}}"##,
        ];
        for (message, expected) in messages.into_iter().zip(expected) {
            let value = envelope("code\"\\\n", message);
            assert_eq!(
                serde_json::to_string(&value).unwrap().as_bytes(),
                expected.as_bytes()
            );
            assert_eq!(
                serde_json::from_str::<ErrorEnvelope>(expected).unwrap(),
                value
            );
        }
    }
}
